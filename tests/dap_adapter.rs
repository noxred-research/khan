//! Real `khan dap --stdio` sessions over Content-Length framing.
//!
//! Expected lines and values derive from the fixture text under
//! `tests/fixtures/dap/`, never from adapter output. With
//! `KHAN_DAP_TRANSCRIPT_DIR` set, every session writes a JSONL transcript
//! (`>` client to adapter, `<` adapter to client) there.
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::thread;
use std::time::Duration;

const CALLS: &str = include_str!("fixtures/dap/calls.kh");
const BUFFER: &str = include_str!("fixtures/dap/buffer.kh");
const TRAP: &str = include_str!("fixtures/dap/trap.kh");
const INVALID: &str = include_str!("fixtures/dap/invalid.kh");
const STRAIGHT: &str = include_str!("fixtures/dap/straight.kh");
const WAIT: Duration = Duration::from_secs(60);

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// 1-based line of the first line whose trimmed text equals `needle`.
fn line_of(source: &str, needle: &str) -> u64 {
    source
        .lines()
        .position(|line| line.trim() == needle)
        .unwrap_or_else(|| panic!("fixture lacks line {needle:?}")) as u64
        + 1
}

struct Workspace {
    root: PathBuf,
}
impl Workspace {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let root = std::env::temp_dir().join(format!(
            "khan-dap-{}-{}-{name}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        for (file, text) in files {
            fs::write(root.join(file), text).unwrap();
        }
        Self { root }
    }
    fn path(&self, file: &str) -> String {
        self.root.join(file).to_str().unwrap().to_owned()
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    incoming: Receiver<Value>,
    pending: Vec<Value>,
    seq: i64,
    transcript: Vec<String>,
    name: String,
}

fn frame(value: &Value) -> Vec<u8> {
    let body = serde_json::to_vec(value).unwrap();
    let mut bytes = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    bytes.extend(body);
    bytes
}

impl Client {
    fn start(name: &str, root: &Path, profile: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_khan"))
            .args([
                "dap",
                "--stdio",
                "--language-profile",
                profile,
                "--source-root",
            ])
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let stdin = child.stdin.take();
        let (sender, incoming) = channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut length = None;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let line = line.trim_end();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(value) = line.strip_prefix("Content-Length: ") {
                        length = Some(value.parse::<usize>().unwrap());
                    }
                }
                let mut body = vec![0; length.expect("Content-Length header")];
                if reader.read_exact(&mut body).is_err() {
                    return;
                }
                if sender.send(serde_json::from_slice(&body).unwrap()).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            stdin,
            incoming,
            pending: Vec::new(),
            seq: 0,
            transcript: Vec::new(),
            name: name.to_owned(),
        }
    }

    fn send_raw(&mut self, bytes: &[u8]) {
        let stdin = self.stdin.as_mut().unwrap();
        stdin.write_all(bytes).unwrap();
        stdin.flush().unwrap();
    }

    fn send(&mut self, command: &str, arguments: Value) -> i64 {
        self.seq += 1;
        let message =
            json!({"seq": self.seq, "type": "request", "command": command, "arguments": arguments});
        self.transcript.push(format!("> {message}"));
        let bytes = frame(&message);
        self.send_raw(&bytes);
        self.seq
    }

    fn next_message(&mut self) -> Value {
        if !self.pending.is_empty() {
            return self.pending.remove(0);
        }
        self.read_message()
    }

    fn read_message(&mut self) -> Value {
        match self.incoming.recv_timeout(WAIT) {
            Ok(message) => {
                self.transcript.push(format!("< {message}"));
                message
            }
            Err(RecvTimeoutError::Timeout) => panic!("{}: adapter silent for {WAIT:?}", self.name),
            Err(RecvTimeoutError::Disconnected) => {
                panic!("{}: adapter closed its output unexpectedly", self.name)
            }
        }
    }

    /// Send a request and return its response, buffering interleaved events.
    fn request(&mut self, command: &str, arguments: Value) -> Value {
        let seq = self.send(command, arguments);
        loop {
            let message = self.read_message();
            if message["type"] == "response" && message["request_seq"] == seq {
                assert_eq!(message["command"], command);
                return message;
            }
            self.pending.push(message);
        }
    }

    fn ok(&mut self, command: &str, arguments: Value) -> Value {
        let response = self.request(command, arguments);
        assert_eq!(response["success"], true, "{command}: {response}");
        response
    }

    fn refused(&mut self, command: &str, arguments: Value, name: &str, id: u64) -> Value {
        let response = self.request(command, arguments);
        assert_eq!(response["success"], false, "{command}: {response}");
        assert_eq!(response["message"], name, "{command}: {response}");
        assert_eq!(response["body"]["error"]["id"], id, "{command}: {response}");
        response
    }

    fn event(&mut self, name: &str) -> Value {
        loop {
            let message = self.next_message();
            if message["type"] == "event" && message["event"] == name {
                return message["body"].clone();
            }
            assert!(
                !(message["type"] == "event" && message["event"] == "terminated"),
                "{}: terminated while waiting for {name}",
                self.name
            );
        }
    }

    /// Collect program output until the `terminated` event; returns (stdout, stderr, exit).
    fn finish(&mut self) -> (String, String, i64) {
        let (mut stdout, mut stderr, mut exit) = (String::new(), String::new(), -1);
        loop {
            let message = self.next_message();
            if message["type"] != "event" {
                continue;
            }
            match message["event"].as_str().unwrap() {
                "output" => {
                    let text = message["body"]["output"].as_str().unwrap();
                    match message["body"]["category"].as_str().unwrap() {
                        "stdout" => stdout.push_str(text),
                        _ => stderr.push_str(text),
                    }
                }
                "exited" => exit = message["body"]["exitCode"].as_i64().unwrap(),
                "terminated" => return (stdout, stderr, exit),
                _ => {}
            }
        }
    }

    fn handshake(&mut self, program: &str, launch: Value) {
        let init = self.ok(
            "initialize",
            json!({"adapterID": "khan-test", "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path"}),
        );
        assert_eq!(init["body"]["supportsConfigurationDoneRequest"], true);
        let mut arguments = json!({"program": program});
        for (key, value) in launch.as_object().unwrap() {
            arguments[key] = value.clone();
        }
        self.ok("launch", arguments);
        self.event("initialized");
    }

    fn breakpoints(&mut self, program: &str, lines: &[u64]) -> Value {
        let list: Vec<Value> = lines.iter().map(|line| json!({"line": line})).collect();
        self.ok(
            "setBreakpoints",
            json!({"source": {"path": program}, "breakpoints": list}),
        )["body"]["breakpoints"]
            .clone()
    }

    fn top_frame(&mut self) -> Value {
        self.ok("stackTrace", json!({"threadId": 1}))["body"]["stackFrames"][0].clone()
    }

    fn variables(&mut self, frame: i64, scope: &str) -> Vec<Value> {
        let scopes = self.ok("scopes", json!({"frameId": frame}))["body"]["scopes"].clone();
        let reference = scopes
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == scope)
            .unwrap()["variablesReference"]
            .clone();
        self.expand(reference)
    }

    fn expand(&mut self, reference: Value) -> Vec<Value> {
        self.ok("variables", json!({"variablesReference": reference}))["body"]["variables"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn disconnect(mut self) {
        let response = self.request("disconnect", json!({}));
        assert_eq!(response["success"], true);
        drop(self.stdin.take());
        let status = self.child.wait().unwrap();
        assert!(status.success(), "{}: adapter exit {status}", self.name);
        self.save_transcript();
    }

    fn save_transcript(&self) {
        if let Ok(dir) = std::env::var("KHAN_DAP_TRANSCRIPT_DIR") {
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                Path::new(&dir).join(format!("{}.jsonl", self.name)),
                self.transcript.join("\n") + "\n",
            )
            .unwrap();
        }
    }
}

fn var<'a>(variables: &'a [Value], name: &str) -> &'a Value {
    variables
        .iter()
        .find(|v| v["name"] == name)
        .unwrap_or_else(|| panic!("variable {name} missing from {variables:?}"))
}

#[test]
fn breakpoint_step_out_next_and_variables_follow_fixture_lines() {
    let workspace = Workspace::new("calls", &[("calls.kh", CALLS)]);
    let program = workspace.path("calls.kh");
    let (in_callee, call_line, let_line, print_line) = (
        line_of(CALLS, "x x +"),
        line_of(CALLS, "21 twice"),
        line_of(CALLS, "let y"),
        line_of(CALLS, "y println"),
    );
    let mut client = Client::start("calls-breakpoint-step", &workspace.root, "legacy");
    client.handshake(&program, json!({}));
    // Declaration header, closing brace and callee/caller statements: only lines
    // on which a statement starts are verified; nothing is moved to a nearby line.
    let header = line_of(CALLS, "fn twice(x i64)->i64{");
    let closing = line_of(CALLS, "}");
    let answers = client.breakpoints(&program, &[in_callee, header, closing, print_line]);
    let verified: Vec<bool> = answers
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["verified"].as_bool().unwrap())
        .collect();
    assert_eq!(verified, [true, false, false, true], "{answers}");
    assert_eq!(answers[1]["line"], header);
    assert!(
        answers[1]["message"]
            .as_str()
            .unwrap()
            .contains("no executable statement")
    );
    client.ok("configurationDone", json!({}));

    let stopped = client.event("stopped");
    assert_eq!(stopped["reason"], "breakpoint");
    assert_eq!(stopped["threadId"], 1);
    let frames = client.ok("stackTrace", json!({"threadId": 1}))["body"].clone();
    assert_eq!(frames["totalFrames"], 2);
    assert_eq!(frames["stackFrames"][0]["name"], "twice");
    assert_eq!(frames["stackFrames"][0]["line"], in_callee);
    assert_eq!(frames["stackFrames"][0]["source"]["path"], program);
    assert_eq!(frames["stackFrames"][1]["name"], "main");
    assert_eq!(frames["stackFrames"][1]["line"], call_line);
    // Named parameter `x` is 21 in the callee; the suspended caller still has the
    // argument on its operand stack at its call form.
    let locals = client.variables(0, "Locals");
    assert_eq!(var(&locals, "x")["value"], "21");
    assert_eq!(var(&locals, "x")["type"], "i64");
    let caller_operands = client.variables(1, "Operand stack");
    assert_eq!(caller_operands.len(), 1);
    assert_eq!(caller_operands[0]["value"], "21");

    // Step out resumes until a statement in the caller on a new line.
    client.ok("stepOut", json!({"threadId": 1}));
    let stopped = client.event("stopped");
    assert_eq!(stopped["reason"], "step");
    let frame = client.top_frame();
    assert_eq!(
        (frame["name"].clone(), frame["line"].clone()),
        (json!("main"), json!(let_line))
    );
    let operands = client.variables(0, "Operand stack");
    assert_eq!(operands.len(), 1);
    assert_eq!(
        operands[0]["value"], "42",
        "the callee's result is on the stack"
    );

    client.ok("next", json!({"threadId": 1}));
    assert_eq!(
        client.event("stopped")["reason"],
        "breakpoint",
        "breakpoint wins over step"
    );
    let frame = client.top_frame();
    assert_eq!(frame["line"], print_line);
    let locals = client.variables(0, "Locals");
    assert_eq!(var(&locals, "y")["value"], "42");

    client.ok("continue", json!({"threadId": 1}));
    let (stdout, stderr, exit) = client.finish();
    assert_eq!((stdout.as_str(), stderr.as_str(), exit), ("42\n", "", 0));
    // After termination nothing is stopped.
    client.refused("stackTrace", json!({"threadId": 1}), "not_stopped", 1008);
    client.disconnect();
}

#[test]
fn stop_on_entry_then_step_in_enters_the_callee() {
    let workspace = Workspace::new("entry", &[("calls.kh", CALLS)]);
    let program = workspace.path("calls.kh");
    let mut client = Client::start("calls-entry-step-in", &workspace.root, "legacy");
    client.handshake(&program, json!({"stopOnEntry": true}));
    client.ok("configurationDone", json!({}));
    assert_eq!(client.event("stopped")["reason"], "entry");
    let frame = client.top_frame();
    assert_eq!(
        (frame["name"].clone(), frame["line"].clone()),
        (json!("main"), json!(line_of(CALLS, "21 twice")))
    );

    client.ok("stepIn", json!({"threadId": 1}));
    assert_eq!(client.event("stopped")["reason"], "step");
    let frames = client.ok("stackTrace", json!({"threadId": 1}))["body"]["stackFrames"].clone();
    assert_eq!(frames[0]["name"], "twice");
    assert_eq!(frames[0]["line"], line_of(CALLS, "x x +"));

    // `next` inside the callee's only statement leaves it: the next statement on a
    // new line is in the caller, at a shallower depth.
    client.ok("next", json!({"threadId": 1}));
    assert_eq!(client.event("stopped")["reason"], "step");
    let frame = client.top_frame();
    assert_eq!(
        (frame["name"].clone(), frame["line"].clone()),
        (json!("main"), json!(line_of(CALLS, "let y")))
    );
    client.ok("continue", json!({}));
    let (stdout, _, exit) = client.finish();
    assert_eq!((stdout.as_str(), exit), ("42\n", 0));
    client.disconnect();
}

#[test]
fn buffer_values_expand_with_bounded_children() {
    let workspace = Workspace::new("buffer", &[("buffer.kh", BUFFER)]);
    let program = workspace.path("buffer.kh");
    let print_line = line_of(BUFFER, "values 0 buffer.get println");
    let mut client = Client::start("buffer-variables", &workspace.root, "legacy");
    client.handshake(&program, json!({}));
    client.breakpoints(&program, &[print_line]);
    client.ok("configurationDone", json!({}));
    assert_eq!(client.event("stopped")["reason"], "breakpoint");
    let locals = client.variables(0, "Locals");
    let values = var(&locals, "values");
    assert_eq!(values["type"], "Buffer<i64>");
    // The fixture allocates two elements and writes 42 into index 0.
    assert_eq!(values["value"], "len 2 [42, 0]");
    let reference = values["variablesReference"].clone();
    assert!(reference.as_i64().unwrap() > 0);
    let children = client.expand(reference);
    assert_eq!(children.len(), 2);
    assert_eq!(children[0]["name"], "[0]");
    assert_eq!(children[0]["value"], "42");
    assert_eq!(children[1]["value"], "0");
    client.ok("continue", json!({}));
    let (stdout, _, exit) = client.finish();
    assert_eq!((stdout.as_str(), exit), ("42\n", 0));
    client.disconnect();
}

#[test]
fn expression_breakpoints_and_unsupported_requests_get_typed_refusals() {
    let workspace = Workspace::new("refusals", &[("calls.kh", CALLS)]);
    let program = workspace.path("calls.kh");
    let mut client = Client::start("calls-refusals", &workspace.root, "legacy");
    // Requests outside the session order are refused, not guessed.
    client.refused("launch", json!({"program": program}), "wrong_state", 1009);
    client.ok("initialize", json!({"linesStartAt1": true}));
    client.refused("initialize", json!({}), "wrong_state", 1009);
    client.refused(
        "setBreakpoints",
        json!({"source": {"path": program}, "breakpoints": []}),
        "wrong_state",
        1009,
    );
    client.refused("configurationDone", json!({}), "wrong_state", 1009);
    client.ok("launch", json!({"program": program}));
    client.event("initialized");
    for (command, arguments) in [
        ("evaluate", json!({"expression": "1+1", "context": "repl"})),
        (
            "setVariable",
            json!({"variablesReference": 1, "name": "x", "value": "1"}),
        ),
        ("attach", json!({"processId": 1})),
        ("restart", json!({})),
        ("stepBack", json!({"threadId": 1})),
        (
            "setFunctionBreakpoints",
            json!({"breakpoints": [{"name": "twice"}]}),
        ),
        ("setDataBreakpoints", json!({"breakpoints": []})),
        ("readMemory", json!({"memoryReference": "0", "count": 1})),
        (
            "disassemble",
            json!({"memoryReference": "0", "instructionCount": 1}),
        ),
        ("source", json!({"sourceReference": 1})),
        ("noSuchRequest", json!({})),
    ] {
        client.refused(command, arguments, "unsupported_request", 1001);
    }
    client.refused("stackTrace", json!({"threadId": 1}), "not_stopped", 1008);
    client.refused("continue", json!({"threadId": 1}), "not_stopped", 1008);
    client.refused("pause", json!({"threadId": 1}), "wrong_state", 1009);
    client.refused(
        "setExceptionBreakpoints",
        json!({"filters": ["all"]}),
        "unsupported_argument",
        1004,
    );
    client.ok("setExceptionBreakpoints", json!({"filters": []}));

    // Conditions, hit counts, log messages and columns would need execution
    // consent: each stays visibly unverified and never fires.
    let in_callee = line_of(CALLS, "x x +");
    let answers = client.ok(
        "setBreakpoints",
        json!({"source": {"path": program}, "breakpoints": [
            {"line": in_callee, "condition": "x > 0"},
            {"line": in_callee, "hitCondition": "1"},
            {"line": in_callee, "logMessage": "x={x}"},
            {"line": in_callee, "column": 1},
        ]}),
    )["body"]["breakpoints"]
        .clone();
    for answer in answers.as_array().unwrap() {
        assert_eq!(answer["verified"], false);
        assert!(
            answer["message"].as_str().unwrap().contains("refused"),
            "{answer}"
        );
    }
    let other = client.ok(
        "setBreakpoints",
        json!({"source": {"path": "/somewhere/else.kh"}, "breakpoints": [{"line": in_callee}]}),
    )["body"]["breakpoints"][0]
        .clone();
    assert_eq!(other["verified"], false);
    assert!(
        other["message"]
            .as_str()
            .unwrap()
            .contains("not the launched program")
    );
    assert_eq!(
        client.ok("threads", json!({}))["body"]["threads"],
        json!([{"id": 1, "name": "main"}])
    );
    client.refused(
        "continue",
        json!({"threadId": 2}),
        "invalid_arguments",
        1003,
    );
    client.ok("configurationDone", json!({}));
    let (stdout, _, exit) = client.finish();
    assert_eq!(
        (stdout.as_str(), exit),
        ("42\n", 0),
        "unverified breakpoints never stop the run"
    );
    client.refused("configurationDone", json!({}), "wrong_state", 1009);
    client.disconnect();
}

#[test]
fn launch_is_confined_to_the_operator_root_and_known_arguments() {
    let workspace = Workspace::new("launch", &[("calls.kh", CALLS), ("notes.txt", "x")]);
    let outside = Workspace::new("outside", &[("secret.kh", STRAIGHT)]);
    std::os::unix::fs::symlink(
        outside.root.join("secret.kh"),
        workspace.root.join("link.kh"),
    )
    .unwrap();
    fs::create_dir(workspace.root.join("sub")).unwrap();
    let mut client = Client::start("launch-denials", &workspace.root, "legacy");
    client.ok("initialize", json!({}));
    for (program, name, id) in [
        (outside.path("secret.kh"), "launch_denied", 1005),
        (workspace.path("link.kh"), "launch_denied", 1005),
        (workspace.path("notes.txt"), "launch_denied", 1005),
        (workspace.path("sub/../calls.kh"), "launch_denied", 1005),
        ("calls.kh".to_owned(), "launch_denied", 1005),
        (
            workspace.root.to_str().unwrap().to_owned(),
            "launch_denied",
            1005,
        ),
        (workspace.path("missing.kh"), "source_unreadable", 1006),
    ] {
        client.refused("launch", json!({"program": program}), name, id);
    }
    // Authority-bearing or unknown launch fields are refused before any read.
    let program = workspace.path("calls.kh");
    for key in [
        "args",
        "env",
        "cwd",
        "console",
        "runtimeExecutable",
        "stopAtBeginningOfMainSubprogram",
    ] {
        client.refused(
            "launch",
            json!({"program": program, key: "x"}),
            "unsupported_argument",
            1004,
        );
    }
    client.refused(
        "launch",
        json!({"program": program, "noDebug": "yes"}),
        "invalid_arguments",
        1003,
    );
    client.refused("launch", json!({}), "invalid_arguments", 1003);
    client.refused(
        "launch",
        json!({"program": program, "languageProfile": "row-effects-experiment-0"}),
        "unsupported_profile",
        1002,
    );
    client.ok(
        "launch",
        json!({"program": program, "languageProfile": "legacy"}),
    );
    client.disconnect();
}

#[test]
fn compile_errors_refuse_launch_and_traps_report_without_a_stop() {
    let workspace = Workspace::new("errors", &[("invalid.kh", INVALID), ("trap.kh", TRAP)]);
    let mut client = Client::start("compile-error", &workspace.root, "legacy");
    client.ok("initialize", json!({}));
    let response = client.refused(
        "launch",
        json!({"program": workspace.path("invalid.kh")}),
        "compile_failed",
        1007,
    );
    let detail = response["body"]["error"]["format"].as_str().unwrap();
    assert!(detail.contains("E0205"), "{detail}");
    assert!(
        detail.contains(&format!("line {}", line_of(INVALID, "1 true +"))),
        "{detail}"
    );
    client.disconnect();

    let mut client = Client::start("runtime-budget-trap", &workspace.root, "legacy");
    client.handshake(&workspace.path("trap.kh"), json!({}));
    client.ok("configurationDone", json!({}));
    let (stdout, stderr, exit) = client.finish();
    assert_eq!(stdout, "");
    assert!(
        stderr.starts_with("R100: execution instruction budget exhausted"),
        "{stderr}"
    );
    assert!(
        stderr.contains(&format!("trap.kh:{}:", line_of(TRAP, "0 while { true } {"))),
        "{stderr}"
    );
    assert_eq!(exit, 1);
    client.disconnect();
}

#[test]
fn no_debug_ignores_breakpoints_and_terminate_stops_a_stopped_program() {
    let workspace = Workspace::new("nodebug", &[("calls.kh", CALLS)]);
    let program = workspace.path("calls.kh");
    let mut client = Client::start("calls-no-debug", &workspace.root, "legacy");
    client.handshake(&program, json!({"noDebug": true}));
    client.breakpoints(&program, &[line_of(CALLS, "x x +")]);
    client.ok("configurationDone", json!({}));
    let (stdout, _, exit) = client.finish();
    assert_eq!((stdout.as_str(), exit), ("42\n", 0));
    client.disconnect();

    let mut client = Client::start("calls-terminate-while-stopped", &workspace.root, "legacy");
    client.handshake(&program, json!({}));
    client.breakpoints(&program, &[line_of(CALLS, "x x +")]);
    client.ok("configurationDone", json!({}));
    client.event("stopped");
    client.ok("terminate", json!({}));
    let (stdout, _, exit) = client.finish();
    assert_eq!(
        (stdout.as_str(), exit),
        ("", -1),
        "terminated without an exit code or output"
    );
    client.disconnect();
}

#[test]
fn disconnect_while_stopped_ends_the_adapter_cleanly() {
    let workspace = Workspace::new("disconnect", &[("calls.kh", CALLS)]);
    let program = workspace.path("calls.kh");
    let mut client = Client::start("calls-disconnect-while-stopped", &workspace.root, "legacy");
    client.handshake(&program, json!({}));
    client.breakpoints(&program, &[line_of(CALLS, "x x +")]);
    client.ok("configurationDone", json!({}));
    client.event("stopped");
    client.disconnect();

    // EOF instead of disconnect also reaps the debuggee.
    let mut client = Client::start("calls-eof-while-stopped", &workspace.root, "legacy");
    client.handshake(&program, json!({}));
    client.breakpoints(&program, &[line_of(CALLS, "x x +")]);
    client.ok("configurationDone", json!({}));
    client.event("stopped");
    drop(client.stdin.take());
    assert!(client.child.wait().unwrap().success());
}

#[test]
fn unsupported_profiles_and_bad_adapter_arguments_fail_before_any_session() {
    let khan = env!("CARGO_BIN_EXE_khan");
    let workspace = Workspace::new("args", &[]);
    for profile in [
        "data-types-experiment-0",
        "shared-ownership-experiment-0",
        "cpu-concurrency-experiment-0",
        "text-bytes-experiment-0",
    ] {
        let output = Command::new(khan)
            .args([
                "dap",
                "--stdio",
                "--language-profile",
                profile,
                "--source-root",
            ])
            .arg(&workspace.root)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{profile}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("unsupported_profile"),
            "{profile}: {stderr}"
        );
        assert!(
            output.stdout.is_empty(),
            "{profile}: no protocol output on refusal"
        );
    }
    let run = |args: &[&str]| {
        let output = Command::new(khan).args(args).output().unwrap();
        assert!(!output.status.success(), "{args:?}");
        String::from_utf8_lossy(&output.stderr).into_owned()
    };
    assert!(
        run(&[
            "dap",
            "--language-profile",
            "legacy",
            "--source-root",
            "/tmp"
        ])
        .contains("--stdio")
    );
    assert!(
        run(&["dap", "--stdio", "--source-root", "/tmp"]).contains("explicit --language-profile")
    );
    assert!(run(&["dap", "--stdio", "--language-profile", "legacy"]).contains("--source-root"));
    assert!(
        run(&[
            "dap",
            "--stdio",
            "--language-profile",
            "legacy",
            "--source-root",
            "relative"
        ])
        .contains("absolute")
    );
    assert!(
        run(&[
            "dap",
            "--stdio",
            "--language-profile",
            "legacy",
            "--source-root",
            "/nonexistent-khan-dap-root"
        ])
        .contains("source root unavailable")
    );
    assert!(
        run(&[
            "dap",
            "--stdio",
            "--language-profile",
            "legacy",
            "--source-root",
            "/tmp",
            "--attach"
        ])
        .contains("unsupported dap option")
    );
}

#[test]
fn malformed_framing_and_messages_fail_closed() {
    let workspace = Workspace::new("framing", &[("straight.kh", STRAIGHT)]);
    for (name, bytes) in [
        ("missing length", b"X-Other: 1\r\n\r\n{}".to_vec()),
        (
            "duplicate length",
            b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}".to_vec(),
        ),
        (
            "oversized length",
            b"Content-Length: 99999999\r\n\r\n".to_vec(),
        ),
        ("not json", frame_bytes(b"not json")),
        (
            "duplicate keys",
            frame_bytes(br#"{"seq":1,"seq":2,"type":"request","command":"initialize"}"#),
        ),
        (
            "response from client",
            frame_bytes(
                br#"{"seq":1,"type":"response","request_seq":1,"success":true,"command":"x"}"#,
            ),
        ),
        (
            "event from client",
            frame_bytes(br#"{"seq":1,"type":"event","event":"x"}"#),
        ),
        (
            "missing seq",
            frame_bytes(br#"{"type":"request","command":"initialize"}"#),
        ),
        (
            "negative seq",
            frame_bytes(br#"{"seq":-1,"type":"request","command":"initialize"}"#),
        ),
        (
            "fractional seq",
            frame_bytes(br#"{"seq":1.5,"type":"request","command":"initialize"}"#),
        ),
        (
            "non-string command",
            frame_bytes(br#"{"seq":1,"type":"request","command":7}"#),
        ),
        ("truncated header", b"Content-Length: 5".to_vec()),
    ] {
        let mut client = Client::start(
            &format!("framing-{}", name.replace(' ', "-")),
            &workspace.root,
            "legacy",
        );
        client.send_raw(&bytes);
        drop(client.stdin.take());
        let status = client.child.wait().unwrap();
        assert!(
            !status.success(),
            "{name}: protocol violation must end the adapter with an error"
        );
    }
}

fn frame_bytes(body: &[u8]) -> Vec<u8> {
    let mut bytes = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

#[test]
fn clean_eof_before_launch_is_a_normal_end() {
    let workspace = Workspace::new("eof", &[]);
    let mut client = Client::start("eof-before-launch", &workspace.root, "legacy");
    client.ok("initialize", json!({}));
    drop(client.stdin.take());
    assert!(client.child.wait().unwrap().success());
    client.save_transcript();
}

#[test]
fn row_effects_profile_runs_the_same_session_shape() {
    const SOURCE: &str = "fn twice(x i64)->i64 effects []{\nx x +\n}\nfn main() effects [host-io trap]{\n21 twice\nlet y\ny println\n}\n";
    let workspace = Workspace::new("rowfx", &[("rowfx.kh", SOURCE)]);
    let program = workspace.path("rowfx.kh");
    let mut client = Client::start(
        "row-effects-breakpoint",
        &workspace.root,
        "row-effects-experiment-0",
    );
    client.handshake(
        &program,
        json!({"languageProfile": "row-effects-experiment-0"}),
    );
    let answers = client.breakpoints(&program, &[line_of(SOURCE, "x x +")]);
    assert_eq!(answers[0]["verified"], true);
    client.ok("configurationDone", json!({}));
    assert_eq!(client.event("stopped")["reason"], "breakpoint");
    assert_eq!(client.top_frame()["name"], "twice");
    client.ok("continue", json!({}));
    let (stdout, _, exit) = client.finish();
    assert_eq!((stdout.as_str(), exit), ("42\n", 0));
    client.disconnect();
}

#[test]
fn clients_that_number_requests_from_zero_are_served_and_extra_initialize_fields_ignored() {
    let workspace = Workspace::new("seq0", &[]);
    let mut client = Client::start(
        "seq-from-zero-vimspector-initialize",
        &workspace.root,
        "legacy",
    );
    let message = json!({"seq": 0, "type": "request", "command": "initialize", "arguments": {
        "adapterID": "khan-dap", "clientID": "vimspector", "clientName": "Vimspector", "locale": "en_GB",
        "linesStartAt1": true, "columnsStartAt1": true, "pathFormat": "path",
        "supportsVariableType": true, "supportsRunInTerminalRequest": true,
        "supportsMemoryReferences": true, "supportsStartDebuggingRequest": true}});
    client.transcript.push(format!("> {message}"));
    client.send_raw(&frame(&message));
    let response = client.read_message();
    assert_eq!(response["request_seq"], 0);
    assert_eq!(response["success"], true, "{response}");
    assert_eq!(response["body"]["supportsConfigurationDoneRequest"], true);
    client.seq = 0;
    client.disconnect();
}
