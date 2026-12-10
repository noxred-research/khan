#!/usr/bin/env python3
"""Test-only DAP tee: sits between a real editor client and the real `khan dap`.

The harness (run_dap.py) names this file as the adapter executable.  It runs the real
khan executable (KHAN_DAP_TEE_REAL) with the argv it was given, forwards every
Content-Length frame in both directions byte-for-byte, and appends one JSON line per
frame to KHAN_DAP_TEE_LOG.  It never alters, drops, reorders or synthesizes a frame.  It
is not part of any shipped editor configuration. It may be chained (see KHAN_DAP_TEE_NEXT_*).

Because some clients end an adapter by killing it (Emacs `delete-process` sends SIGKILL),
khan is started by a small monitor process in its own session: the monitor owns the real
child, so the true exit status of khan is recorded even when the tee itself is killed.

Log records (one JSON object per line, appended atomically):
  {"meta": "start", "tee_pid", "adapter_pid", "argv"}
  {"dir": "client->adapter" | "adapter->client", "n", "t", "bytes", "sha256" of the exact
   body bytes, "message": parsed JSON body}
  {"dir": ..., "malformed": "...", "bytes"}      a header block that is not a valid frame
  {"dir": "adapter-stderr", "text"}
  {"meta": "exit", "returncode": int, "signal": int|null}   written by the monitor; the tee exits with khan's status (128+signal if signalled)
"""
import hashlib
import json
import os
import subprocess
import sys
import threading
import time

MONITOR = r"""
import json, os, subprocess, sys, time
real, log_path, start = sys.argv[1], sys.argv[2], float(sys.argv[3])
argv = sys.argv[4:]
fd = os.open(log_path, os.O_WRONLY | os.O_APPEND)
def record(entry):
    entry["t"] = round(time.monotonic() - start, 4)
    os.write(fd, (json.dumps(entry, separators=(",", ":")) + "\n").encode())
child = subprocess.Popen([real] + argv)
record({"meta": "start", "tee_pid": os.getppid(), "adapter_pid": child.pid, "argv": [real] + argv})
code = child.wait()
record({"meta": "exit", "returncode": code, "signal": -code if code < 0 else None})
sys.exit(128 - code if code < 0 else code)
"""


def read_frame(stream):
    """Return (raw_bytes, body_bytes|None, problem|None); raw_bytes empty at EOF."""
    raw = b""
    length = None
    while True:
        line = stream.readline()
        if not line:
            return raw, None, ("eof inside header" if raw else None)
        raw += line
        if line in (b"\r\n", b"\n"):
            break
        name, _, value = line.partition(b":")
        if name.strip().lower() == b"content-length":
            try:
                length = int(value.strip())
            except ValueError:
                return raw, None, "bad Content-Length"
    if length is None or length < 0 or length > 64 * 1024 * 1024:
        return raw, None, "missing or oversized Content-Length"
    body = b""
    while len(body) < length:
        chunk = stream.read(length - len(body))
        if not chunk:
            return raw + body, None, "eof inside body"
        body += chunk
    return raw + body, body, None


def main() -> None:
    real = os.environ["KHAN_DAP_TEE_REAL"]
    log_path = os.environ["KHAN_DAP_TEE_LOG"]
    os.close(os.open(log_path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600))
    log_fd = os.open(log_path, os.O_WRONLY | os.O_APPEND)
    start = time.monotonic()
    log_lock = threading.Lock()
    counters = {"client->adapter": 0, "adapter->client": 0}

    def record(entry):
        entry["t"] = round(time.monotonic() - start, 4)
        data = (json.dumps(entry, ensure_ascii=False, separators=(",", ":")) + "\n").encode()
        with log_lock:
            os.write(log_fd, data)

    in_read, in_write = os.pipe()
    out_read, out_write = os.pipe()
    err_read, err_write = os.pipe()
    # Chaining (client -> tee -> guard -> tee -> gdb): KHAN_DAP_TEE_NEXT_REAL/_LOG configure a
    # second tee further down the chain. This tee removes its own REAL/LOG from its child's
    # environment and promotes NEXT_* to REAL/LOG; without NEXT_* the child sees no tee variables.
    child_env = {k: v for k, v in os.environ.items() if k not in ("KHAN_DAP_TEE_REAL", "KHAN_DAP_TEE_LOG")}
    if "KHAN_DAP_TEE_NEXT_REAL" in child_env:
        child_env["KHAN_DAP_TEE_REAL"] = child_env.pop("KHAN_DAP_TEE_NEXT_REAL")
        child_env["KHAN_DAP_TEE_LOG"] = child_env.pop("KHAN_DAP_TEE_NEXT_LOG")
    monitor = subprocess.Popen([sys.executable, "-c", MONITOR, real, log_path, repr(start)] + sys.argv[1:],
                     stdin=in_read, stdout=out_write, stderr=err_write, start_new_session=True, close_fds=True,
                     env=child_env)
    for fd in (in_read, out_write, err_write):
        os.close(fd)
    to_adapter = os.fdopen(in_write, "wb", buffering=0)
    from_adapter = os.fdopen(out_read, "rb")
    adapter_stderr = os.fdopen(err_read, "rb")
    to_client = os.fdopen(os.dup(1), "wb", buffering=0)

    def forward(direction, source, sink, close_sink):
        try:
            while True:
                raw, body, problem = read_frame(source)
                if raw:
                    sink.write(raw)
                if problem or body is None:
                    if raw or problem:
                        record({"dir": direction, "malformed": problem or "empty", "bytes": len(raw)})
                    break
                counters[direction] += 1
                entry = {"dir": direction, "n": counters[direction], "bytes": len(body),
                         "sha256": hashlib.sha256(body).hexdigest()}
                try:
                    entry["message"] = json.loads(body)
                except ValueError:
                    entry["malformed"] = "body is not JSON"
                record(entry)
        except OSError:
            pass
        finally:
            if close_sink:
                try:
                    sink.close()
                except OSError:
                    pass

    def pump_stderr():
        for line in iter(adapter_stderr.readline, b""):
            record({"dir": "adapter-stderr", "text": line.decode(errors="replace")})
            try:
                os.write(2, line)
            except OSError:
                pass

    threads = [
        threading.Thread(target=forward, args=("client->adapter", sys.stdin.buffer, to_adapter, True), daemon=True),
        threading.Thread(target=forward, args=("adapter->client", from_adapter, to_client, False)),
        threading.Thread(target=pump_stderr),
    ]
    for thread in threads:
        thread.start()
    for thread in threads[1:]:
        thread.join()
    os.close(log_fd)
    code = monitor.wait()
    # The stdin reader is a daemon thread that may still block in read(); leave without
    # interpreter shutdown, which would abort on its buffered-reader lock.
    os._exit(code)


if __name__ == "__main__":
    main()
