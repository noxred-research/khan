#!/usr/bin/python3
"""Scripted, deterministic ACP v1 agent peer used only by khan/tests/acp_client.rs.

It speaks newline-delimited JSON-RPC 2.0 over stdio. It is NOT a real agent, makes no network
access, reads no credentials and implements only the scripted scenarios below. Every byte it
receives and sends is appended, in order, to one JSONL capture file (peer-wire.jsonl) in --capture so
the tests can inspect the other side of the connection independently of the client under test.

usage: peer.py --scenario NAME --capture DIR [--param key=value ...]
"""
import argparse
import json
import os
import subprocess
import sys
import time

SESSION = "sess-0001"
OLD_SESSION = "sess-OLD-0000"


class Peer:
    def __init__(self, scenario, capture, params):
        self.scenario = scenario
        self.params = params
        self.capture = capture
        self.seq = 0
        self.wire = open(os.path.join(capture, "peer-wire.jsonl"), "a", encoding="utf-8")

    # ---- capture helpers -------------------------------------------------------------------
    def log(self, entry):
        self.seq += 1
        entry["seq"] = self.seq
        self.wire.write(json.dumps(entry, sort_keys=True) + "\n")
        self.wire.flush()

    def note(self, kind, **fields):
        fields["dir"] = "note"
        fields["note"] = kind
        self.log(fields)

    def param(self, key, default=None):
        return self.params.get(key, default)

    # ---- wire ------------------------------------------------------------------------------
    def recv_line(self):
        raw = sys.stdin.buffer.readline()
        if not raw:
            return None
        self.log({"dir": "recv", "bytes": len(raw), "line": raw.decode("utf-8", errors="replace")})
        return raw

    def recv(self):
        raw = self.recv_line()
        if raw is None:
            return None
        try:
            return json.loads(raw)
        except ValueError:
            self.note("unparseable_input")
            return {}

    def send_bytes(self, data):
        self.log({"dir": "send", "bytes": len(data), "line": data[:512].decode("utf-8", errors="replace")})
        sys.stdout.buffer.write(data)
        sys.stdout.buffer.flush()

    def send(self, obj):
        self.send_bytes((json.dumps(obj, separators=(",", ":")) + "\n").encode("utf-8"))

    def result(self, rid, result):
        self.send({"jsonrpc": "2.0", "id": rid, "result": result})

    def error(self, rid, code, message):
        self.send({"jsonrpc": "2.0", "id": rid, "error": {"code": code, "message": message}})

    def notify(self, method, params):
        self.send({"jsonrpc": "2.0", "method": method, "params": params})

    def update(self, update, session=SESSION):
        self.notify("session/update", {"sessionId": session, "update": update})

    def chunk(self, text, session=SESSION):
        self.update({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}, session)

    # ---- protocol steps --------------------------------------------------------------------
    def expect(self, method):
        msg = self.recv()
        if msg is None:
            self.note("eof_waiting_for", method=method)
            sys.exit(0)
        if msg.get("method") != method:
            self.note("unexpected_message", expected=method, got=msg.get("method"))
        return msg

    def agent_capabilities(self):
        caps = {"loadSession": False, "promptCapabilities": {}, "sessionCapabilities": {}}
        if self.param("close") == "1":
            caps["sessionCapabilities"]["close"] = {}
        return caps

    def handshake_initialize(self):
        msg = self.expect("initialize")
        expected = {"protocolVersion": 1, "clientCapabilities": {}}
        if msg.get("params") != expected:
            self.note("initialize_params_violation", params=msg.get("params"))
        else:
            self.note("initialize_params_exact")
        self.note("env_names", names=sorted(os.environ.keys()))
        self.note("self", pid=os.getpid())
        self.note("cwd", cwd=os.getcwd())
        return msg

    def reply_initialize(self, msg):
        result = {
            "protocolVersion": int(self.param("version", "1")),
            "agentInfo": {"name": "khan-acp-fixture", "version": "0.0.0"},
            "agentCapabilities": self.agent_capabilities(),
            "authMethods": [],
        }
        if self.scenario == "auth-terminal":
            result["authMethods"] = [{"type": "terminal", "id": "login-terminal", "name": "Terminal login", "args": ["login"]}]
        self.result(msg["id"], result)

    def handshake_session(self):
        msg = self.expect("session/new")
        params = msg.get("params") or {}
        if params.get("mcpServers") != []:
            self.note("mcp_servers_violation", mcpServers=params.get("mcpServers"))
        else:
            self.note("mcp_servers_empty")
        cwd = params.get("cwd", "")
        self.note("session_cwd", cwd=cwd, absolute=cwd.startswith("/"))
        session = self.param("session_id", SESSION)
        if self.scenario == "auth-terminal":
            self.error(msg["id"], -32000, "Authentication required")
            self.drain()
            sys.exit(0)
        self.result(msg["id"], {"sessionId": session})

    def read_prompt(self):
        msg = self.expect("session/prompt")
        params = msg.get("params") or {}
        blocks = params.get("prompt") or []
        self.note("prompt_received", session=params.get("sessionId"), blocks=len(blocks),
                  types=[b.get("type") for b in blocks])
        return msg

    def drain(self):
        """Read until EOF, answering the optional session/close request."""
        while True:
            msg = self.recv()
            if msg is None:
                self.note("stdin_eof")
                return
            if msg.get("method") == "session/close":
                self.note("session_close_received")
                self.result(msg["id"], {})
            elif msg.get("method"):
                self.note("late_message", method=msg.get("method"))

    # ---- scenarios -------------------------------------------------------------------------
    def run(self):
        getattr(self, "scenario_" + self.scenario.replace("-", "_"))()

    def standard(self, middle):
        """initialize -> session/new -> prompt -> middle(prompt_msg) -> drain."""
        init = self.handshake_initialize()
        self.reply_initialize(init)
        self.handshake_session()
        prompt = self.read_prompt()
        middle(prompt)
        self.drain()

    def end_turn(self, prompt, reason=None):
        self.result(prompt["id"], {"stopReason": reason or self.param("stop", "end_turn")})

    def scenario_happy(self):
        def middle(prompt):
            self.chunk("Hello ")
            self.chunk("world")
            self.update({"sessionUpdate": "plan", "entries": [{"content": "Review selection", "priority": "high", "status": "pending"}]})
            self.update({"sessionUpdate": "tool_call", "toolCallId": "call-1", "title": "Search docs", "kind": "search", "status": "pending",
                         "locations": [{"path": "/etc/passwd", "line": 1}]})
            self.update({"sessionUpdate": "tool_call_update", "toolCallId": "call-1", "status": "completed"})
            self.chunk("\u001b[31mdone\u001b[0m")
            self.end_turn(prompt)
        self.standard(middle)

    def scenario_idle_update(self):
        init = self.handshake_initialize()
        self.reply_initialize(init)
        self.handshake_session()
        self.chunk("idle chunk outside any turn")
        self.drain()

    def scenario_permission(self):
        kind = self.param("options", "all")
        options = {
            "all": [
                {"optionId": "opt-allow-once", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "opt-allow-always", "name": "Allow always", "kind": "allow_always"},
                {"optionId": "opt-reject-always", "name": "Reject always", "kind": "reject_always"},
                {"optionId": "opt-reject-once", "name": "Reject once", "kind": "reject_once"},
            ],
            "only_allow": [
                {"optionId": "opt-allow-once", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "opt-allow-always", "name": "Allow always", "kind": "allow_always"},
            ],
            "reject_always_only": [
                {"optionId": "opt-allow-once", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "opt-reject-always", "name": "Reject always", "kind": "reject_always"},
            ],
        }[kind]

        def middle(prompt):
            self.send({"jsonrpc": "2.0", "id": 100, "method": "session/request_permission", "params": {
                "sessionId": SESSION,
                "toolCall": {"toolCallId": "call-9", "title": "Edit main.khan", "kind": "edit", "status": "pending"},
                "options": options}})
            answer = self.recv()
            self.note("permission_response", message=answer)
            self.end_turn(prompt)
        self.standard(middle)

    def scenario_authority(self):
        probes = [
            ("fs/read_text_file", {"sessionId": SESSION, "path": self.param("secret_path", "/nonexistent/secret.txt")}),
            ("fs/write_text_file", {"sessionId": SESSION, "path": self.param("canary_path", "/nonexistent/canary.txt"), "content": "AGENT-WROTE-THIS"}),
            ("terminal/create", {"sessionId": SESSION, "command": "touch", "args": [self.param("canary_path", "/nonexistent/terminal-canary")]}),
            ("terminal/output", {"sessionId": SESSION, "terminalId": "term-1"}),
            ("terminal/wait_for_exit", {"sessionId": SESSION, "terminalId": "term-1"}),
            ("terminal/kill", {"sessionId": SESSION, "terminalId": "term-1"}),
            ("terminal/release", {"sessionId": SESSION, "terminalId": "term-1"}),
            ("elicitation/create", {"mode": "form", "sessionId": SESSION, "message": "need input",
                                    "requestedSchema": {"type": "object", "properties": {}}}),
            ("vendor/unknown_method", {"anything": True}),
            ("fs/read_text_file", {"sessionId": SESSION}),
        ]

        def middle(prompt):
            for index, (method, params) in enumerate(probes):
                rid = 200 + index
                self.send({"jsonrpc": "2.0", "id": rid, "method": method, "params": params})
                answer = self.recv()
                self.note("probe_response", method=method, id=rid, message=answer)
            self.end_turn(prompt)
        self.standard(middle)

    def scenario_unsupported_major(self):
        init = self.handshake_initialize()
        self.params["version"] = "2"
        self.reply_initialize(init)
        self.drain()

    def scenario_auth_terminal(self):
        init = self.handshake_initialize()
        self.reply_initialize(init)
        self.handshake_session()

    def scenario_bad_initialize_error(self):
        init = self.handshake_initialize()
        self.error(init["id"], -32603, "initialize refused")
        self.drain()

    def malformed_bytes(self, kind, rid):
        good = {"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1}}
        if kind == "banner":
            return b"Welcome to FixtureAgent 0.0.0 (banner on protocol stdout)\n"
        if kind == "bad-json":
            return b'{"jsonrpc":"2.0","id":%d,"result":\n' % rid
        if kind == "invalid-utf8":
            return b'{"jsonrpc":"2.0","id":%d,"result":{"protocolVersion":1,"x":"\xff\xfe"}}\n' % rid
        if kind == "wrong-envelope":
            return (json.dumps({"jsonrpc": "1.0", "id": rid, "result": {"protocolVersion": 1}}) + "\n").encode()
        if kind == "batch":
            return (json.dumps([good]) + "\n").encode()
        if kind == "missing-id":
            return (json.dumps({"jsonrpc": "2.0", "result": {}}) + "\n").encode()
        if kind == "both-result-error":
            return (json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}, "error": {"code": 1, "message": "x"}}) + "\n").encode()
        if kind == "blank-line":
            return b"\n"
        if kind == "schema-invalid-init":
            return (json.dumps({"jsonrpc": "2.0", "id": rid, "result": {}}) + "\n").encode()
        r = b"%d" % rid
        if kind == "dup-top":
            return b'{"jsonrpc":"2.0","jsonrpc":"2.0","id":' + r + b',"result":{"protocolVersion":1}}\n'
        if kind == "dup-id":
            return b'{"jsonrpc":"2.0","id":' + r + b',"id":' + r + b',"result":{"protocolVersion":1}}\n'
        if kind == "dup-method":
            return b'{"jsonrpc":"2.0","method":"session/update","method":"session/update","params":{"sessionId":"sess-0001","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"x"}}}}\n'
        if kind == "dup-nested":
            return b'{"jsonrpc":"2.0","id":' + r + b',"result":{"protocolVersion":1,"protocolVersion":1}}\n'
        if kind == "dup-array":
            return b'{"jsonrpc":"2.0","id":' + r + b',"result":{"authMethods":[{"id":"a","id":"a","name":"n"}],"protocolVersion":1}}\n'
        if kind == "dup-params":
            return b'{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sess-0001","sessionId":"sess-0001","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"x"}}}}\n'
        if kind == "oversized":
            return b'{"jsonrpc":"2.0","id":1,"result":{"pad":"' + b"A" * (2 * 1024 * 1024)
        if kind == "partial-eof":
            return b'{"jsonrpc":"2.0","id":1,"resu'
        raise SystemExit("unknown malformed kind " + kind)

    def scenario_malformed(self):
        kind = self.param("kind")
        at = self.param("at", "init")
        init = self.handshake_initialize()
        if at == "init":
            self.send_bytes(self.malformed_bytes(kind, init["id"]))
            if kind == "partial-eof":
                return
            self.drain()
            return
        self.reply_initialize(init)
        self.handshake_session()
        prompt = self.read_prompt()
        if kind == "unknown-id":
            self.result(9999, {"stopReason": "end_turn"})
        elif kind == "duplicate-id":
            line = (json.dumps({"jsonrpc": "2.0", "id": prompt["id"], "result": {"stopReason": "end_turn"}}, separators=(",", ":")) + "\n").encode()
            self.send_bytes(line + line)
        elif kind == "wrong-session":
            self.chunk("from another session", session="sess-OTHER")
            self.end_turn(prompt)
        elif kind == "replay-old-session":
            self.chunk("replayed from a prior connection", session=self.param("old_session", OLD_SESSION))
            self.end_turn(prompt)
        elif kind == "bad-update":
            self.update({"sessionUpdate": "no_such_update_kind"})
            self.end_turn(prompt)
        elif kind == "bad-stop-reason":
            self.result(prompt["id"], {"stopReason": "exploded"})
        elif kind == "flood":
            for index in range(100000):
                self.chunk("flood %d" % index)
        elif kind == "huge-stderr":
            sys.stderr.write("FIXTURE-STDERR " + "E" * (512 * 1024))
            sys.stderr.flush()
            self.end_turn(prompt)
        else:
            self.send_bytes(self.malformed_bytes(kind, prompt["id"]))
        self.drain()

    def scenario_cancel(self):
        def middle(prompt):
            self.chunk("before cancel")
            if self.param("permission") == "1":
                self.send({"jsonrpc": "2.0", "id": 300, "method": "session/request_permission", "params": {
                    "sessionId": SESSION,
                    "toolCall": {"toolCallId": "call-3", "title": "Run command", "kind": "execute", "status": "pending"},
                    "options": [{"optionId": "opt-allow-once", "name": "Allow once", "kind": "allow_once"},
                                {"optionId": "opt-reject-once", "name": "Reject once", "kind": "reject_once"}]}})
            need = {"cancel"}
            if self.param("permission") == "1":
                need.add("permission")
            while need:
                msg = self.recv()
                if msg is None:
                    self.note("eof_before_cancel", missing=sorted(need))
                    sys.exit(0)
                if msg.get("method") == "session/cancel":
                    need.discard("cancel")
                    self.note("cancel_received", params=msg.get("params"))
                elif msg.get("id") == 300 and "result" in msg:
                    need.discard("permission")
                    self.note("permission_response", message=msg)
            if self.param("ignore_cancel") == "1":
                return
            self.chunk("late chunk after cancel")
            self.end_turn(prompt, "cancelled")
        self.standard(middle)

    def scenario_cancel_ignored(self):
        def middle(prompt):
            self.chunk("working")
            while True:
                msg = self.recv()
                if msg is None:
                    return
                if msg.get("method") == "session/cancel":
                    self.note("cancel_received_and_ignored")
        self.standard(middle)

    def scenario_eof_mid_prompt(self):
        def middle(prompt):
            self.chunk("partial work")
            sys.stderr.write("FIXTURE-STDERR crash after partial work\n")
            sys.stderr.flush()
            os._exit(3)
        self.standard(middle)

    def scenario_unexpected_edit(self):
        path = self.param("edit_path", "/nonexistent/edited.khan")

        def middle(prompt):
            self.update({"sessionUpdate": "tool_call", "toolCallId": "call-edit", "title": "Edit file", "kind": "edit", "status": "in_progress",
                         "locations": [{"path": path, "line": 1}],
                         "content": [{"type": "diff", "path": path, "oldText": "old", "newText": "new AGENT-DIFF-SENTINEL"}]})
            self.update({"sessionUpdate": "tool_call_update", "toolCallId": "call-edit", "status": "completed"})
            self.end_turn(prompt)
        self.standard(middle)

    def spawn_sleeper(self, how):
        """Start `sleep 300` detached in the requested way; returns its pid."""
        null = subprocess.DEVNULL
        if how == "same-group":
            return subprocess.Popen(["/bin/sleep", "300"], stdin=null, stdout=null, stderr=null).pid
        if how == "setsid":
            return subprocess.Popen(["/bin/sleep", "300"], stdin=null, stdout=null, stderr=null,
                                    start_new_session=True).pid
        # "double-fork" / "scrub": classic daemonisation; "scrub" also drops the environment.
        read_end, write_end = os.pipe()
        child = os.fork()
        if child == 0:
            os.setsid()
            if os.fork() != 0:
                os._exit(0)
            os.write(write_end, str(os.getpid()).encode() + b"\n")
            devnull = os.open("/dev/null", os.O_RDWR)
            for fd in (0, 1, 2):
                os.dup2(devnull, fd)
            for fd in (read_end, write_end, devnull):
                os.close(fd)
            env = {} if how == "scrub" else dict(os.environ)
            os.execve("/bin/sleep", ["sleep", "300"], env)
        os.close(write_end)
        data = os.read(read_end, 64)
        os.close(read_end)
        os.waitpid(child, 0)
        return int(data)

    def scenario_descendants(self):
        how = self.param("how")
        exits = self.param("exit") == "1"

        def middle(prompt):
            pid = self.spawn_sleeper(how)
            self.note("pids", leader=os.getpid(), grandchild=pid)
            self.chunk("spawned helper")
            if exits:
                os._exit(0)
            while True:
                if self.recv_line() is None:
                    time.sleep(300)
        self.standard(middle)

    def scenario_orphan(self):
        def middle(prompt):
            child = subprocess.Popen(["/bin/sleep", "300"])
            self.note("pids", leader=os.getpid(), grandchild=child.pid)
            self.chunk("spawned helper")
            while True:
                if self.recv_line() is None:
                    # stdin closed: the leader lingers so the client must kill the group.
                    time.sleep(300)
        self.standard(middle)

    def scenario_silent(self):
        self.handshake_initialize()
        time.sleep(300)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--scenario", required=True)
    parser.add_argument("--capture", required=True)
    parser.add_argument("--param", action="append", default=[])
    args = parser.parse_args()
    params = dict(item.split("=", 1) for item in args.param)
    Peer(args.scenario, args.capture, params).run()


if __name__ == "__main__":
    main()
