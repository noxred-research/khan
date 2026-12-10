#!/usr/bin/env python3
"""Allow-list DAP proxy between an editor DAP client and `gdb --interpreter=dap`.

GDB's DAP server can run code on request: `evaluate` (expressions, inferior function
calls and, in the `repl` context, arbitrary GDB commands such as `shell`), `setVariable`,
conditional/hit-count/log breakpoints (expressions run at every hit), memory writes,
`attach`, ... Khan's native-debug launcher therefore never lets those requests reach GDB.
This guard is the adapter the editor starts:

    python3 dap-guard.py --program ABS_EXE --cwd ABS_DIR --source ABS_KH -- ABS_GDB gdb-args...

It runs GDB with exactly the argument vector after `--` (no shell), forwards only the
requests listed in ALLOWED, and answers every other request itself with a typed failed
response (`message` is the refusal name, `body.error.id` its id), so the client shows a
visible error. It has no configuration and executes nothing itself.

Source integrity (before any GDB process exists): the guard reads the executable's ELF
with bounded pure Python (no tools), finds the one Khan `scalar-dwarf-native-v1` compile
unit, and compares (a) the SHA-256 in its producer string `sourceHash:` and (b) the MD5 of
the source's entry in the DWARF 5 line-table file table with the hashes of the bytes of
`--source` on disk. Any difference, a missing or ambiguous Khan compile unit, a missing
`.debug_str`, a truncated or malformed ELF, or an unreadable, symlinked or over-budget
source REFUSES the session: the guard then answers `initialize`, answers `launch` with a
failed `source_integrity_failed` response (id 1020) carrying the reason, refuses every
other request, and never starts GDB. Modification times play no part in the decision.
Coverage: standalone single-file programs only (the contract has no imports or includes);
the executable is read once here and executed later by GDB, so a replacement in between is
only limited by the launcher's ownership/permission checks.

Rewrites (all visible in the client-side wire transcript):
* `initialize` response: capabilities reduced to configurationDone and terminate; no
  exception-breakpoint filters, so a client does not offer conditions, logpoints,
  function/data/instruction breakpoints, evaluate-for-hover or set-variable.
* `launch`: (after the integrity check) accepted only for the explicit program and cwd (plus the informational
  `name`/`type`/`request`); forwarded as exactly {program, cwd}.
* `setBreakpoints`: only plain `line` breakpoints for a `.kh` file directly in the cwd are
  forwarded; a breakpoint with any other field (condition, hitCondition, logMessage,
  column, ...) is answered `verified:false` here and never reaches GDB.
* Every adapter-to-client message is renumbered with the guard's own `seq`.

Malformed framing, a non-DAP message or a non-request from the client ends the session
with status 2 and stops GDB (fail closed).
"""
import json
import os
import signal
import subprocess
import sys
import threading

ALLOWED = {
    "initialize", "launch", "setBreakpoints", "setExceptionBreakpoints", "configurationDone",
    "threads", "stackTrace", "scopes", "variables", "continue", "next", "stepIn", "stepOut",
    "pause", "terminate", "disconnect",
}
CAPABILITIES = ("supportsConfigurationDoneRequest", "supportsTerminateRequest")
REFUSALS = {
    "unsupported_request": 1001,
    "unsupported_argument": 1004,
    "launch_denied": 1005,
    "source_integrity_failed": 1020,
}
MAX_FRAME = 1 << 20
LAUNCH_KEYS = {"program", "cwd", "name", "type", "request"}
BREAKPOINT_REQUEST_KEYS = {"source", "breakpoints", "lines", "sourceModified"}
STACK_KEYS = {"threadId", "startFrame", "levels"}
VARIABLE_KEYS = {"variablesReference", "filter", "start", "count"}
STEP_KEYS = {"threadId", "singleThread", "granularity"}

# --- source integrity ---------------------------------------------------------------------
import hashlib  # noqa: E402
import re  # noqa: E402
import stat  # noqa: E402
import struct  # noqa: E402

SOURCE_BUDGET = 1 << 20          # the contract's original-source ceiling (1 MiB)
MAX_ELF_BYTES = 1 << 30
MAX_SECTIONS = 4096
MAX_SECTION_BYTES = 64 << 20
MAX_UNITS = 65536
MAX_ABBREVS = 65536
MAX_ATTRIBUTES = 256
MAX_FILES = 65536
PRODUCER = re.compile(r"Khan scalar-dwarf-native-v1 sourceLanguage:Khan debugNameCarrier:C\+\+ sourceHash:([0-9a-f]{64})")
NEEDED = (".debug_info", ".debug_abbrev", ".debug_str", ".debug_str_offsets", ".debug_line", ".debug_line_str")
SHF_COMPRESSED = 0x800


class Integrity(Exception):
    """A reason the source/executable pair cannot be trusted; the session is refused."""


class Cursor:
    def __init__(self, data, position=0, label="data", limit=None):
        self.data, self.position, self.label = data, position, label
        self.limit = len(data) if limit is None else min(limit, len(data))

    def take(self, count):
        end = self.position + count
        if count < 0 or end > self.limit:
            raise Integrity(f"truncated or malformed {self.label}")
        chunk = self.data[self.position:end]
        self.position = end
        return chunk

    def u(self, size):
        return int.from_bytes(self.take(size), "little")

    def uleb(self):
        value, shift = 0, 0
        while True:
            byte = self.u(1)
            value |= (byte & 0x7F) << shift
            shift += 7
            if not byte & 0x80:
                return value
            if shift > 63:
                raise Integrity(f"oversized LEB128 in {self.label}")

    def sleb(self):
        value, shift = 0, 0
        while True:
            byte = self.u(1)
            value |= (byte & 0x7F) << shift
            shift += 7
            if not byte & 0x80:
                return value - (1 << shift) if byte & 0x40 else value
            if shift > 63:
                raise Integrity(f"oversized LEB128 in {self.label}")

    def cstring(self):
        end = self.data.find(b"\0", self.position, self.limit)
        if end < 0:
            raise Integrity(f"unterminated string in {self.label}")
        text = self.data[self.position:end]
        self.position = end + 1
        return text


def c_string_at(section, offset, label):
    if not 0 <= offset < len(section):
        raise Integrity(f"string offset outside {label}")
    return Cursor(section, offset, label).cstring().decode("utf-8", "replace")


def read_elf_sections(path):
    """Bounded read of the ELF64 little-endian section table; returns {name: bytes} for NEEDED."""
    try:
        descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
    except OSError as error:
        raise Integrity(f"executable unreadable: {error.strerror}") from None
    with os.fdopen(descriptor, "rb") as handle:
        info = os.fstat(handle.fileno())
        if not stat.S_ISREG(info.st_mode):
            raise Integrity("executable is not a regular file")
        size = info.st_size
        if size > MAX_ELF_BYTES:
            raise Integrity("executable exceeds the integrity-check size budget")
        header = handle.read(64)
        if len(header) < 4 or header[:4] != b"\x7fELF":
            raise Integrity("not an ELF file")
        if len(header) < 64:
            raise Integrity("truncated or malformed ELF header")
        if header[4] != 2 or header[5] != 1:
            raise Integrity("only little-endian ELF64 executables are supported")
        (_, _, _, _, _, section_offset, _, _, _, _, section_size, section_count, name_index) = struct.unpack(
            "<HHIQQQIHHHHHH", header[16:64])
        if section_count == 0 or section_size < 64 or section_count > MAX_SECTIONS or name_index >= section_count:
            raise Integrity("truncated or malformed ELF section table")
        if section_offset + section_size * section_count > size:
            raise Integrity("truncated ELF: section headers lie outside the file")
        handle.seek(section_offset)
        table = handle.read(section_size * section_count)
        if len(table) != section_size * section_count:
            raise Integrity("truncated ELF: section headers lie outside the file")
        sections = []
        for index in range(section_count):
            entry = table[index * section_size:index * section_size + 64]
            name, kind, flags, _, offset, length = struct.unpack("<IIQQQQ", entry[:40])
            sections.append((name, kind, flags, offset, length))

        def body(section, limit):
            _, kind, flags, offset, length = section
            if kind == 8:
                raise Integrity("a needed debug section has no file contents")
            if flags & SHF_COMPRESSED:
                raise Integrity("compressed debug sections are not supported")
            if length > limit or offset > size or offset + length > size:
                raise Integrity("truncated ELF: a section lies outside the file or exceeds the budget")
            handle.seek(offset)
            data = handle.read(length)
            if len(data) != length:
                raise Integrity("truncated ELF: a section lies outside the file")
            return data

        names = body(sections[name_index], 1 << 20)
        found = {}
        for section in sections:
            if section[0] >= len(names):
                raise Integrity("section name offset outside .shstrtab")
            label = Cursor(names, section[0], ".shstrtab").cstring().decode("ascii", "replace")
            if label in NEEDED:
                if label in found:
                    raise Integrity(f"duplicate section {label}")
                found[label] = body(section, MAX_SECTION_BYTES)
    for label in (".debug_str", ".debug_info", ".debug_abbrev", ".debug_line"):
        if label not in found:
            raise Integrity(f"{label} is missing (no usable debug information)")
    return found


def parse_abbrevs(data, offset):
    cursor = Cursor(data, offset, ".debug_abbrev")
    table = {}
    while True:
        code = cursor.uleb()
        if code == 0:
            return table
        if len(table) >= MAX_ABBREVS:
            raise Integrity(".debug_abbrev exceeds the integrity-check budget")
        tag, children = cursor.uleb(), cursor.u(1)
        attributes = []
        while True:
            name, form = cursor.uleb(), cursor.uleb()
            implicit = cursor.sleb() if form == 0x21 else None
            if name == 0 and form == 0:
                break
            attributes.append((name, form, implicit))
            if len(attributes) > MAX_ATTRIBUTES:
                raise Integrity(".debug_abbrev exceeds the integrity-check budget")
        table[code] = (tag, children, attributes)


FIXED = {0x0b: 1, 0x05: 2, 0x06: 4, 0x07: 8, 0x0c: 1, 0x11: 1, 0x12: 2, 0x13: 4, 0x14: 8, 0x1c: 4, 0x20: 8,
         0x24: 8, 0x25: 1, 0x26: 2, 0x28: 4, 0x29: 1, 0x2a: 2, 0x2c: 4, 0x1e: 16}


def read_form(cursor, form, implicit, address_size, offset_size):
    """Return ('str'|'strx'|'int'|'other', value) for one attribute value."""
    if form == 0x08:
        return "str", cursor.cstring().decode("utf-8", "replace")
    if form in (0x0e, 0x1f, 0x17, 0x10, 0x1d):
        return ("strp" if form == 0x0e else "line_strp" if form == 0x1f else "int"), cursor.u(offset_size)
    if form in (0x25, 0x26, 0x28):        # DW_FORM_strx1/2/4: indices into .debug_str_offsets, not plain integers
        return "strx", cursor.u(FIXED[form])
    if form in FIXED:
        return "int", cursor.u(FIXED[form])
    if form in (0x1a, 0x1b, 0x15, 0x0f, 0x22, 0x23):
        value = cursor.uleb()
        return ("strx" if form == 0x1a else "int"), value
    if form == 0x0d:
        return "int", cursor.sleb()
    if form == 0x01:
        return "int", cursor.u(address_size)
    if form == 0x27:
        return "strx", cursor.u(3)
    if form == 0x2b:
        return "int", cursor.u(3)
    if form == 0x19:
        return "int", 1
    if form == 0x21:
        return "int", implicit
    if form in (0x18, 0x09):
        cursor.take(cursor.uleb())
        return "other", None
    if form == 0x0a:
        cursor.take(cursor.u(1))
        return "other", None
    if form == 0x03:
        cursor.take(cursor.u(2))
        return "other", None
    if form == 0x04:
        cursor.take(cursor.u(4))
        return "other", None
    raise Integrity(f"unsupported DWARF form 0x{form:x}")


def khan_units(sections):
    """Yield dicts {name, hash, stmt_list} for every DWARF 5 unit whose producer is Khan's."""
    info, abbrev, strings = sections[".debug_info"], sections[".debug_abbrev"], sections[".debug_str"]
    offsets = sections.get(".debug_str_offsets", b"")
    cursor, count = Cursor(info, 0, ".debug_info"), 0
    while cursor.position < len(info):
        count += 1
        if count > MAX_UNITS:
            raise Integrity(".debug_info exceeds the integrity-check unit budget")
        length = cursor.u(4)
        offset_size = 4
        if length == 0xFFFFFFFF:
            length, offset_size = cursor.u(8), 8
        end = cursor.position + length
        if length < 12 or end > len(info):
            raise Integrity("truncated or malformed .debug_info unit")
        unit = Cursor(info, cursor.position, ".debug_info unit", limit=end)
        cursor.position = end
        version = unit.u(2)
        if version != 5:
            continue                      # runtime/other units: not Khan's contract
        unit_type, address_size, abbrev_offset = unit.u(1), unit.u(1), unit.u(offset_size)
        if unit_type != 1:
            continue
        table = parse_abbrevs(abbrev, abbrev_offset)
        code = unit.uleb()
        if code not in table:
            raise Integrity("compile unit DIE uses an unknown abbreviation")
        values = {}
        for name, form, implicit in table[code][2]:
            values[name] = read_form(unit, form, implicit, address_size, offset_size)

        def text(attribute):
            kind, value = values.get(attribute, (None, None))
            if kind == "str":
                return value
            if kind == "strp":
                return c_string_at(strings, value, ".debug_str")
            if kind == "strx":
                base = values.get(0x72, ("int", 8 if offset_size == 4 else 16))[1]
                slot = base + value * offset_size
                if slot + offset_size > len(offsets):
                    raise Integrity("string index outside .debug_str_offsets")
                return c_string_at(strings, int.from_bytes(offsets[slot:slot + offset_size], "little"), ".debug_str")
            return None
        producer = text(0x25)
        match = PRODUCER.fullmatch(producer) if producer else None
        if match:
            yield {"name": text(0x03), "sha256": match.group(1), "stmt_list": values.get(0x10, (None, None))[1]}


def file_table_md5s(sections, stmt_list, name):
    """MD5 values (hex) of every file-table entry called `name` in the DWARF 5 line program header."""
    line, line_str, strings = sections[".debug_line"], sections.get(".debug_line_str", b""), sections[".debug_str"]
    if stmt_list is None:
        raise Integrity("the Khan compile unit has no line table")
    cursor = Cursor(line, stmt_list, ".debug_line")
    length = cursor.u(4)
    offset_size = 4
    if length == 0xFFFFFFFF:
        length, offset_size = cursor.u(8), 8
    if cursor.position + length > len(line):
        raise Integrity("truncated or malformed .debug_line")
    cursor = Cursor(line, cursor.position, ".debug_line", limit=cursor.position + length)
    if cursor.u(2) != 5:
        raise Integrity("the Khan line table is not DWARF 5")
    address_size, selector_size = cursor.u(1), cursor.u(1)
    cursor.u(offset_size)                 # header_length
    cursor.take(3)                        # min_inst_length, max_ops, default_is_stmt
    cursor.take(2)                        # line_base, line_range
    opcode_base = cursor.u(1)
    cursor.take(max(opcode_base - 1, 0))

    def entry_format():
        count = cursor.u(1)
        return [(cursor.uleb(), cursor.uleb()) for _ in range(count)]

    def entries(formats, limit):
        total = cursor.uleb()
        if total > limit:
            raise Integrity(".debug_line file table exceeds the integrity-check budget")
        for _ in range(total):
            row = {}
            for content, form in formats:
                kind, value = read_form(cursor, form, None, address_size, offset_size)
                if kind == "line_strp":
                    value = c_string_at(line_str, value, ".debug_line_str")
                elif kind == "strp":
                    value = c_string_at(strings, value, ".debug_str")
                elif form == 0x1e:
                    value = cursor.data[cursor.position - 16:cursor.position].hex()
                row[content] = value
            yield row

    list(entries(entry_format(), MAX_FILES))   # directories
    found = []
    for row in entries(entry_format(), MAX_FILES):
        if row.get(1) == name:
            found.append(row.get(5))
    del selector_size
    return found


def check_integrity(program, source, cwd):
    """Raise Integrity unless the executable's recorded hashes match the bytes of `source`."""
    for label, path in (("program", program), ("source", source), ("cwd", cwd)):
        if not isinstance(path, str) or not os.path.isabs(path) or "\0" in path or os.path.normpath(path) != path:
            raise Integrity(f"{label} is not a normalized absolute path")
    if not source.endswith(".kh") or os.path.dirname(source) != cwd:
        raise Integrity("source is not a .kh file directly in the source root")
    try:
        descriptor = os.open(source, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
    except OSError as error:
        raise Integrity(f"source unreadable or a symlink: {error.strerror}") from None
    with os.fdopen(descriptor, "rb") as handle:
        info = os.fstat(handle.fileno())
        if not stat.S_ISREG(info.st_mode):
            raise Integrity("source is not a regular file")
        if info.st_size > SOURCE_BUDGET:
            raise Integrity("source exceeds the 1 MiB original-source budget")
        data = handle.read(SOURCE_BUDGET + 1)
    if len(data) > SOURCE_BUDGET:
        raise Integrity("source exceeds the 1 MiB original-source budget")
    sha256, md5 = hashlib.sha256(data).hexdigest(), hashlib.md5(data, usedforsecurity=False).hexdigest()
    sections = read_elf_sections(program)
    units = list(khan_units(sections))
    if not units:
        raise Integrity("the executable has no Khan scalar-dwarf-native-v1 compile unit with a sourceHash "
                        "(not built with --native-debug scalar-dwarf-native-v1), so the source cannot be verified")
    if len(units) != 1:
        raise Integrity("the executable has more than one Khan compile unit; only standalone single-file programs are supported")
    unit, basename = units[0], os.path.basename(source)
    if unit["name"] != basename:
        raise Integrity(f"the executable was built from {unit['name']!r}, not {basename!r}")
    if unit["sha256"] != sha256:
        raise Integrity("source SHA-256 differs from the sourceHash recorded in the executable: "
                        f"source {sha256}, executable {unit['sha256']}; rebuild with --native-debug scalar-dwarf-native-v1")
    recorded = file_table_md5s(sections, unit["stmt_list"], basename)
    if not recorded or any(value != md5 for value in recorded):
        raise Integrity("source MD5 differs from, or is absent in, the DWARF line-table file entry: "
                        f"source {md5}, executable {recorded}")
    return {"sha256": sha256, "md5": md5, "bytes": len(data)}



class Fatal(Exception):
    pass


def read_frame(stream):
    """Return the parsed message, or None at a clean EOF; raise Fatal on anything malformed."""
    length = None
    seen = False
    while True:
        line = stream.readline(8192)
        if not line:
            if seen:
                raise Fatal("end of input inside a header")
            return None
        seen = True
        if not line.endswith(b"\n"):
            raise Fatal("oversized header line")
        if line in (b"\r\n", b"\n"):
            break
        name, _, value = line.partition(b":")
        if name.strip().lower() == b"content-length":
            if length is not None:
                raise Fatal("duplicate Content-Length")
            try:
                length = int(value.strip())
            except ValueError:
                raise Fatal("bad Content-Length") from None
    if length is None or not 0 <= length <= MAX_FRAME:
        raise Fatal("missing or oversized Content-Length")
    body = stream.read(length)
    if len(body) != length:
        raise Fatal("end of input inside a body")

    def reject_duplicates(pairs):
        keys = [key for key, _ in pairs]
        if len(keys) != len(set(keys)):
            raise Fatal("duplicate JSON object key")
        return dict(pairs)

    try:
        message = json.loads(body, object_pairs_hook=reject_duplicates)
    except ValueError:
        raise Fatal("body is not JSON") from None
    if not isinstance(message, dict):
        raise Fatal("message is not an object")
    return message


class Guard:
    def __init__(self, program, cwd, source, gdb_argv):
        self.program, self.cwd, self.source = program, cwd, source
        self.out_lock = threading.Lock()
        self.out_seq = 0
        self.pending = {}
        self.pending_lock = threading.Lock()
        self.to_gdb_lock = threading.Lock()
        self.client_out = os.fdopen(os.dup(1), "wb", buffering=0)
        # The integrity check runs before any GDB process exists.
        try:
            self.integrity, self.refused = check_integrity(program, source, cwd), None
        except Integrity as problem:
            self.integrity, self.refused = None, str(problem)
        if self.refused is None:
            self.child = subprocess.Popen(gdb_argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                          cwd=cwd, close_fds=True)
            self.to_gdb = self.child.stdin
        else:
            self.child = self.to_gdb = None

    # --- output -----------------------------------------------------------------------
    def emit(self, message):
        with self.out_lock:
            self.out_seq += 1
            message = dict(message, seq=self.out_seq)
            body = json.dumps(message, separators=(",", ":")).encode()
            self.client_out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)

    def send_gdb(self, message):
        body = json.dumps(message, separators=(",", ":")).encode()
        with self.to_gdb_lock:
            self.to_gdb.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
            self.to_gdb.flush()

    def refuse(self, request, name, why):
        self.emit({"type": "response", "request_seq": request["seq"], "success": False,
                   "command": request["command"], "message": name,
                   "body": {"error": {"id": REFUSALS[name], "format": f"{name}: {why}", "showUser": False}}})

    # --- client -> gdb ------------------------------------------------------------------
    def client_loop(self):
        try:
            while True:
                message = read_frame(sys.stdin.buffer)
                if message is None:
                    break
                self.handle_request(message)
        except Fatal as problem:
            sys.stderr.write(f"dap-guard: protocol error: {problem}\n")
            self.fail()
        except OSError:
            pass
        except EOFError:
            pass
        finally:
            if self.to_gdb is not None:
                try:
                    self.to_gdb.close()
                except OSError:
                    pass

    def fail(self):
        self.failed = True
        if self.child is not None:
            self.child.kill()

    def handle_refused(self, request, command):
        """Source integrity failed: GDB was never started. Answer initialize, refuse launch with the reason, refuse the rest."""
        reason = self.refused
        if command == "initialize":
            body = {key: True for key in CAPABILITIES}
            body["exceptionBreakpointFilters"] = []
            self.emit({"type": "response", "request_seq": request["seq"], "success": True, "command": command, "body": body})
        elif command == "launch":
            self.refuse(request, "source_integrity_failed", reason)
        elif command in ("disconnect", "terminate"):
            self.emit({"type": "response", "request_seq": request["seq"], "success": True, "command": command})
            if command == "disconnect":
                raise EOFError
        else:
            self.refuse(request, "launch_denied", f"the session was refused: {reason}")

    failed = False

    def handle_request(self, request):
        seq, command = request.get("seq"), request.get("command")
        if request.get("type") != "request" or not isinstance(command, str) \
                or not isinstance(seq, int) or isinstance(seq, bool) or seq < 0:
            raise Fatal("not a DAP request")
        arguments = request.get("arguments", {})
        if not isinstance(arguments, dict):
            raise Fatal("arguments is not an object")
        if command not in ALLOWED:
            return self.refuse(request, "unsupported_request",
                               f"{command} is refused: GDB can execute code or change the program on this request")
        if self.refused is not None:
            return self.handle_refused(request, command)
        handler = getattr(self, "request_" + command, None)
        if handler is not None:
            return handler(request, arguments)
        extra = None
        allowed_keys = {
            "stackTrace": STACK_KEYS, "variables": VARIABLE_KEYS, "next": STEP_KEYS, "stepIn": STEP_KEYS,
            "stepOut": STEP_KEYS, "continue": {"threadId", "singleThread"}, "pause": {"threadId"},
            "scopes": {"frameId"}, "threads": set(), "configurationDone": set(), "terminate": {"restart"},
            "disconnect": {"restart", "terminateDebuggee", "suspendDebuggee"},
        }[command]
        bad = sorted(set(arguments) - allowed_keys)
        if bad:
            return self.refuse(request, "unsupported_argument", f"{command} argument(s) refused: {', '.join(bad)}")
        if arguments.get("granularity", "statement") not in ("statement", "line"):
            return self.refuse(request, "unsupported_argument", "granularity instruction is refused")
        if arguments.get("restart"):
            return self.refuse(request, "unsupported_argument", "restart is refused")
        self.forward(request, extra)

    def forward(self, request, extra):
        with self.pending_lock:
            self.pending[request["seq"]] = (request["command"], extra)
        self.send_gdb(request)

    def request_initialize(self, request, arguments):
        if arguments.get("pathFormat", "path") != "path":
            return self.refuse(request, "unsupported_argument", "only pathFormat path is supported")
        self.forward(request, None)

    def request_launch(self, request, arguments):
        bad = sorted(set(arguments) - LAUNCH_KEYS)
        if bad:
            return self.refuse(request, "unsupported_argument", f"launch argument(s) refused: {', '.join(bad)}")
        if arguments.get("program") != self.program:
            return self.refuse(request, "launch_denied", "program is not the explicitly configured executable")
        if arguments.get("cwd", self.cwd) != self.cwd:
            return self.refuse(request, "launch_denied", "cwd is not the explicitly configured source root")
        forwarded = dict(request, arguments={"program": self.program, "cwd": self.cwd})
        with self.pending_lock:
            self.pending[request["seq"]] = ("launch", None)
        self.send_gdb(forwarded)

    def request_setExceptionBreakpoints(self, request, arguments):
        if arguments.get("filters") not in ([], None) or arguments.get("filterOptions") or arguments.get("exceptionOptions"):
            return self.refuse(request, "unsupported_argument", "exception breakpoints are refused")
        self.forward(dict(request, arguments={"filters": []}), None)

    def request_setBreakpoints(self, request, arguments):
        bad = sorted(set(arguments) - BREAKPOINT_REQUEST_KEYS)
        source = arguments.get("source")
        entries = arguments.get("breakpoints", [])
        if bad or not isinstance(source, dict) or not isinstance(entries, list) \
                or not all(isinstance(entry, dict) for entry in entries):
            return self.refuse(request, "unsupported_argument", "setBreakpoints arguments refused")
        path = source.get("path")
        in_root = (isinstance(path, str) and path.endswith(".kh") and "\0" not in path
                   and os.path.dirname(path) == self.cwd and os.path.basename(path) not in ("", ".kh"))
        plain = [in_root and set(entry) == {"line"} and isinstance(entry["line"], int)
                 and not isinstance(entry["line"], bool) and entry["line"] > 0 for entry in entries]
        forwarded = [entry for entry, ok in zip(entries, plain) if ok]
        extra = {"plain": plain}
        if not in_root:
            # Nothing is forwarded for a source outside the explicit root, not even a clear.
            self.emit({"type": "response", "request_seq": request["seq"], "success": True,
                       "command": "setBreakpoints",
                       "body": {"breakpoints": [self.unverified("source is not a .kh file directly in the source root")
                                                for _ in entries]}})
            return
        message = dict(request, arguments={"source": {"path": path}, "breakpoints": forwarded})
        with self.pending_lock:
            self.pending[request["seq"]] = ("setBreakpoints", extra)
        self.send_gdb(message)

    @staticmethod
    def unverified(why):
        return {"verified": False, "message": f"refused by the guard: {why}"}

    # --- gdb -> client ------------------------------------------------------------------
    def gdb_loop(self):
        while True:
            message = read_frame(self.child.stdout)
            if message is None:
                return
            kind = message.get("type")
            if kind == "response":
                with self.pending_lock:
                    command, extra = self.pending.pop(message.get("request_seq"), (None, None))
                if command == "initialize" and message.get("success"):
                    body = message.get("body") or {}
                    message["body"] = {key: body[key] for key in CAPABILITIES if body.get(key)}
                    message["body"]["exceptionBreakpointFilters"] = []
                elif command == "setBreakpoints" and message.get("success"):
                    returned = iter((message.get("body") or {}).get("breakpoints", []))
                    merged = []
                    for ok in extra["plain"]:
                        merged.append(next(returned, self.unverified("GDB returned no entry")) if ok else
                                      self.unverified("conditions, hit counts, log messages and columns are not forwarded"))
                    message["body"] = {"breakpoints": merged}
                self.emit(message)
            elif kind == "event":
                self.emit(message)
            elif kind == "request":
                # A reverse request (runInTerminal, startDebugging) is never forwarded.
                self.send_gdb({"type": "response", "request_seq": message.get("seq", 0), "success": False,
                               "command": message.get("command", ""), "message": "unsupported_request"})
            else:
                raise Fatal("GDB sent a non-DAP message")

    def run(self):
        if self.refused is not None:
            # No GDB process exists: answer the client from here until it disconnects or closes its input.
            self.client_loop()
            return 0
        reader = threading.Thread(target=self.client_loop, daemon=True)
        reader.start()
        try:
            self.gdb_loop()
        except Fatal as problem:
            sys.stderr.write(f"dap-guard: {problem}\n")
            self.fail()
        except OSError:
            pass
        # GDB closed its output: it has exited or is exiting.
        try:
            code = self.child.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.child.kill()
            code = self.child.wait()
        if self.failed:
            return 2
        return 128 - code if code < 0 else code

    def stop(self):
        if self.child is not None:
            self.child.terminate()


def main():
    argv = sys.argv[1:]
    try:
        split = argv.index("--")
        options = dict(zip(argv[0:split:2], argv[1:split:2]))
        if split != 6 or set(options) != {"--program", "--cwd", "--source"}:
            raise ValueError
    except ValueError:
        sys.stderr.write("usage: dap-guard.py --program ABS_EXE --cwd ABS_DIR --source ABS_KH -- ABS_GDB gdb-args...\n")
        return 2
    gdb_argv = argv[split + 1:]
    for path in (options["--program"], options["--cwd"], options["--source"], gdb_argv[0] if gdb_argv else ""):
        if not os.path.isabs(path):
            sys.stderr.write("dap-guard: program, cwd, source and gdb must be absolute paths\n")
            return 2
    guard = Guard(options["--program"], options["--cwd"], options["--source"], gdb_argv)
    signal.signal(signal.SIGTERM, lambda *_: guard.stop())
    signal.signal(signal.SIGINT, lambda *_: guard.stop())
    return guard.run()


if __name__ == "__main__":
    code = main()
    sys.stdout.flush()
    os._exit(code)
