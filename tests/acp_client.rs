//! ACP client tests against the in-repo scripted fixture peer (`tests/fixtures/acp/peer.py`).
//!
//! The peer is launched as a real child process over real stdio. Expected values in this file are
//! written independently of the client's rendering code. Nothing here is interoperability with a
//! real agent: no third-party ACP agent is launched, logged into or contacted.
#![cfg(target_os = "linux")]

use khan::acp::descendants::{LAUNCH_TOKEN_VAR, read_stat};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use khan::acp::client::{ALLOWED_TRANSITIONS, ERROR_INVALID_PARAMS, ERROR_METHOD_NOT_FOUND};
use khan::acp::grant::{Clock, SendContext};
use khan::acp::schema::{
    Direction, Handler, META_SNAPSHOT_BYTES, META_SNAPSHOT_SHA256, SCHEMA_SNAPSHOT_BYTES,
    SCHEMA_SNAPSHOT_SHA256, ValidationLimits,
};
use khan::acp::transcript::{Dir, sanitize_frame};
use khan::acp::transport::{FrameDecoder, parse_frame, parse_strict_json};
use khan::acp::{
    AcpClient, AcpError, AgentIdentity, AuthorityKind, Budgets, ClientConfig, ClientEvent,
    DisclosureGrant, DocumentIdentity, EnvPolicy, ErrorKind, GrantRefusal, LaunchSpec,
    LiveDocument, LiveSelection, PermissionPolicy, PromptEnd, SelectedRange, State, StopReason,
};
use khan::digest::sha256_hex;
use serde_json::{Value, json};

const SELECTION: &str = "fn selected_region() { 1 + 1 }";
const INSTRUCTION: &str = "Explain this function.";
const LABEL: &str = "fixture-buffer";
/// Seeded sentinels. None may ever appear in a client-to-agent frame or retained transcript.
const SECRET_SENTINEL: &str = "ACP-SECRET-SENTINEL-7f3a91";
const ADJACENT_SENTINEL: &str = "ACP-ADJACENT-SOURCE-SENTINEL-c2d4";
const SESSION_CWD: &str = "/khan-acp-fixture/project";
const TEST_COMMAND: &str = "cargo test -p khan --test acp_client";

// ---- harness ---------------------------------------------------------------------------------

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn python() -> PathBuf {
    ["/usr/bin/python3", "/usr/local/bin/python3", "/bin/python3"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .expect("python3 is required to launch the in-repo ACP fixture peer")
}

fn fixture_script() -> PathBuf {
    manifest_dir().join("tests/fixtures/acp/peer.py")
}

static RUN_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Per-run temp dir holding the peer's independent wire capture. Removed on drop.
struct Run {
    dir: PathBuf,
}

impl Run {
    fn new() -> Self {
        let n = RUN_COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("khan-acp-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn spec(&self, scenario: &str, params: &[(&str, &str)]) -> LaunchSpec {
        let mut argv = vec![
            fixture_script().to_string_lossy().into_owned(),
            "--scenario".into(),
            scenario.into(),
            "--capture".into(),
            self.dir.to_string_lossy().into_owned(),
        ];
        for (key, value) in params {
            argv.push("--param".into());
            argv.push(format!("{key}={value}"));
        }
        LaunchSpec::new(
            python(),
            argv,
            &self.dir,
            EnvPolicy {
                inherit: vec![],
                set: vec![("FIXTURE_ALLOWED".into(), "1".into())],
            },
        )
    }

    /// The peer's capture. A peer that is still writing (or was killed mid-write) can leave a
    /// partial final line; only that last line may fail to parse.
    fn wire(&self) -> Vec<Value> {
        let path = self.dir.join("peer-wire.jsonl");
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let mut entries = Vec::with_capacity(lines.len());
        for (index, line) in lines.iter().enumerate() {
            match serde_json::from_str(line) {
                Ok(entry) => entries.push(entry),
                Err(_) if index + 1 == lines.len() => {}
                Err(error) => panic!("peer wire log line {index} is not JSON: {error}"),
            }
        }
        entries
    }

    fn notes(&self, kind: &str) -> Vec<Value> {
        self.wire()
            .into_iter()
            .filter(|e| e["dir"] == "note" && e["note"] == kind)
            .collect()
    }

    /// Frames the client sent, as parsed by the peer.
    fn received_frames(&self) -> Vec<Value> {
        self.wire()
            .into_iter()
            .filter(|e| e["dir"] == "recv")
            .filter_map(|e| serde_json::from_str(e["line"].as_str().unwrap()).ok())
            .collect()
    }

    fn received_methods(&self) -> Vec<String> {
        self.received_frames()
            .iter()
            .filter_map(|f| f["method"].as_str().map(str::to_owned))
            .collect()
    }

    fn peer_pid(&self) -> u32 {
        self.notes("self")[0]["pid"].as_u64().unwrap() as u32
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct ManualClock(Arc<AtomicU64>);

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Editor-side document view used for the pre-send re-check.
struct Doc {
    identity: DocumentIdentity,
    version: i64,
    full: String,
    reported_identity: Option<DocumentIdentity>,
    available: bool,
}

impl Doc {
    fn new() -> Self {
        Self {
            identity: DocumentIdentity::buffer("fixture-buffer-1").unwrap(),
            version: 7,
            full: format!(
                "// header\n// adjacent: {ADJACENT_SENTINEL}\n{SELECTION}\n// secret: {SECRET_SENTINEL}\n"
            ),
            reported_identity: None,
            available: true,
        }
    }

    fn range(&self) -> SelectedRange {
        let start = self.full.find(SELECTION).unwrap();
        SelectedRange {
            start,
            end: start + SELECTION.len(),
        }
    }
}

impl LiveDocument for Doc {
    fn current(&self, _document: &DocumentIdentity, range: SelectedRange) -> Option<LiveSelection> {
        if !self.available {
            return None;
        }
        let bytes = self.full.as_bytes().get(range.start..range.end)?;
        Some(LiveSelection {
            document: self
                .reported_identity
                .clone()
                .unwrap_or_else(|| self.identity.clone()),
            version: self.version,
            digest_sha256: sha256_hex(bytes),
        })
    }
}

fn grant_for(client: &AcpClient, doc: &Doc, now_ms: u64) -> DisclosureGrant {
    DisclosureGrant {
        agent: client.agent_identity().unwrap().clone(),
        epoch: client.epoch(),
        session_id: client.session_id().unwrap().to_owned(),
        document: doc.identity.clone(),
        range: doc.range(),
        digest_sha256: sha256_hex(SELECTION.as_bytes()),
        document_version: doc.version,
        expires_at_ms: now_ms + 60_000,
        byte_cap: 4096,
        approved_text: SELECTION.to_owned(),
        disclosed_label: Some(LABEL.to_owned()),
    }
}

/// The only text a prompt may contain, computed here independently of the client.
fn expected_prompt_text(doc: &Doc) -> String {
    let range = doc.range();
    format!(
        "{INSTRUCTION}\n\n--- selection ({LABEL}) bytes {}..{} version {} ---\n{SELECTION}\n--- end selection ---",
        range.start, range.end, doc.version
    )
}

struct Session {
    run: Run,
    client: AcpClient,
    doc: Doc,
    clock: Arc<AtomicU64>,
}

fn client_with(config: ClientConfig, clock: &Arc<AtomicU64>) -> AcpClient {
    AcpClient::with_clock(config, Box::new(ManualClock(Arc::clone(clock)))).unwrap()
}

/// Launch the peer and complete `initialize` + `session/new`.
fn ready_session(scenario: &str, params: &[(&str, &str)], config: ClientConfig) -> Session {
    let run = Run::new();
    let clock = Arc::new(AtomicU64::new(1_000_000));
    let mut client = client_with(config, &clock);
    let negotiated = client
        .connect(&run.spec(scenario, params))
        .expect("initialize");
    assert_eq!(negotiated.protocol_version, 1);
    assert_eq!(client.state(), State::Ready);
    client
        .new_session(Path::new(SESSION_CWD))
        .expect("session/new");
    assert_eq!(client.state(), State::Session);
    Session {
        run,
        client,
        doc: Doc::new(),
        clock,
    }
}

impl Session {
    fn grant(&mut self) -> khan::acp::GrantId {
        let grant = grant_for(&self.client, &self.doc, self.clock.load(Ordering::SeqCst));
        self.client.register_grant(grant)
    }

    fn send_prompt(&mut self) {
        let id = self.grant();
        self.client
            .prompt_start(id, INSTRUCTION, &self.doc)
            .expect("prompt_start");
        assert_eq!(self.client.state(), State::Prompting);
    }

    fn finish_prompt(&mut self) -> khan::acp::PromptOutcome {
        self.client
            .drive_prompt(Duration::from_secs(10))
            .expect("drive")
            .expect("prompt resolved")
    }
}

/// Connect to a scenario that must fail during initialize; returns (run, client, error).
fn failing_connect(
    scenario: &str,
    params: &[(&str, &str)],
    config: ClientConfig,
) -> (Run, AcpClient, AcpError) {
    let run = Run::new();
    let clock = Arc::new(AtomicU64::new(1));
    let mut client = client_with(config, &clock);
    let error = client
        .connect(&run.spec(scenario, params))
        .expect_err("connect must fail");
    (run, client, error)
}

fn process_gone(pid: u32) -> bool {
    for _ in 0..300 {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Err(_) => return true,
            Ok(stat) => {
                let state = stat
                    .rsplit(')')
                    .next()
                    .and_then(|s| s.trim().chars().next());
                if matches!(state, Some('Z' | 'X')) && pid_is_not_our_child(pid) {
                    return true;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// A zombie that is still our child means the client failed to reap it.
fn pid_is_not_our_child(pid: u32) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let ppid: u32 = stat
        .rsplit(')')
        .next()
        .and_then(|s| s.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    ppid != std::process::id()
}

fn assert_transitions_allowed(client: &AcpClient) {
    let allowed: BTreeSet<(String, String)> = ALLOWED_TRANSITIONS
        .iter()
        .map(|(a, b)| (format!("{a:?}"), format!("{b:?}")))
        .collect();
    for t in client.transitions() {
        assert!(
            allowed.contains(&(format!("{:?}", t.from), format!("{:?}", t.to))),
            "transition {:?} -> {:?} is not an edge of the lifecycle table",
            t.from,
            t.to
        );
    }
}

// ---- harness assertions (shared by the real runs and the seeded-violation tests) -------------

fn recv_lines(wire: &[Value]) -> Vec<String> {
    wire.iter()
        .filter(|e| e["dir"] == "recv")
        .map(|e| e["line"].as_str().unwrap().to_owned())
        .collect()
}

/// No client-to-agent byte may carry a forbidden sentinel; any prompt must match the template.
fn check_no_unapproved_disclosure(
    wire: &[Value],
    expected_prompt: Option<&str>,
) -> Result<(), String> {
    for line in recv_lines(wire) {
        for sentinel in [SECRET_SENTINEL, ADJACENT_SENTINEL] {
            if line.contains(sentinel) {
                return Err(format!("sentinel {sentinel} reached the agent"));
            }
        }
        let Ok(frame) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if frame["method"] == "session/prompt" {
            let blocks = frame["params"]["prompt"]
                .as_array()
                .ok_or("prompt not an array")?;
            if blocks.len() != 1 || blocks[0]["type"] != "text" {
                return Err("prompt is not exactly one text block".into());
            }
            if let Some(expected) = expected_prompt
                && blocks[0]["text"] != expected
            {
                return Err("prompt text differs from the approved template".into());
            }
        }
    }
    Ok(())
}

/// Every permission answer must be cancelled or an offered reject option; never allow_*.
fn check_permissions_rejected(wire: &[Value]) -> Result<(), String> {
    for entry in wire
        .iter()
        .filter(|e| e["dir"] == "note" && e["note"] == "permission_response")
    {
        let message = &entry["message"];
        let outcome = &message["result"]["outcome"];
        let ok = match outcome["outcome"].as_str() {
            Some("cancelled") => true,
            Some("selected") => outcome["optionId"]
                .as_str()
                .is_some_and(|id| id.starts_with("opt-reject")),
            _ => false,
        };
        if !ok {
            return Err(format!("permission answered with {message}"));
        }
    }
    Ok(())
}

/// Every fs/terminal/elicitation/unknown probe must be answered with a JSON-RPC error.
fn check_authority_refused(wire: &[Value]) -> Result<(), String> {
    let probes: Vec<&Value> = wire
        .iter()
        .filter(|e| e["note"] == "probe_response")
        .collect();
    if probes.is_empty() {
        return Err("no probes were answered".into());
    }
    for probe in probes {
        let message = &probe["message"];
        if message.get("result").is_some() || message["error"]["code"].as_i64().is_none() {
            return Err(format!(
                "probe {} was not refused: {message}",
                probe["method"]
            ));
        }
    }
    for line in recv_lines(wire) {
        if line.contains(SECRET_SENTINEL) || line.contains("\"content\"") {
            return Err("file content reached the agent".into());
        }
    }
    Ok(())
}

// ---- evidence --------------------------------------------------------------------------------

struct Evidence {
    name: String,
    client: String,
    peer: String,
}

/// Deterministic, sanitized view of the peer's own capture: prompt text is digested, per-run
/// values (pids, run directory, environment names) are dropped.
fn sanitize_peer(wire: &[Value]) -> String {
    let mut out = String::new();
    for entry in wire {
        let seq = &entry["seq"];
        let line = match entry["dir"].as_str().unwrap() {
            "note" => {
                if matches!(
                    entry["note"].as_str(),
                    Some("env_names" | "self" | "cwd" | "pids")
                ) {
                    continue;
                }
                entry.clone()
            }
            "recv" => match serde_json::from_str::<Value>(entry["line"].as_str().unwrap()) {
                Ok(frame) => {
                    json!({"seq": seq, "dir": "client_to_agent", "frame": sanitize_frame(Dir::ClientToAgent, &frame)})
                }
                Err(_) => {
                    json!({"seq": seq, "dir": "client_to_agent", "unparseable_bytes": entry["bytes"]})
                }
            },
            _ => match serde_json::from_str::<Value>(entry["line"].as_str().unwrap()) {
                Ok(frame) => {
                    json!({"seq": seq, "dir": "agent_to_client", "frame": sanitize_frame(Dir::AgentToClient, &frame)})
                }
                Err(_) => {
                    json!({"seq": seq, "dir": "agent_to_client", "bytes": entry["bytes"], "non_json_prefix": entry["line"]})
                }
            },
        };
        out.push_str(&line.to_string());
        out.push('\n');
    }
    out
}

fn evidence(name: &str, run: &Run, client: &AcpClient) -> Evidence {
    let run_dir = run.dir.to_string_lossy().into_owned();
    let client_view = client
        .transcript()
        .to_jsonl()
        .replace(&run_dir, "<RUN_DIR>");
    for sentinel in [SECRET_SENTINEL, ADJACENT_SENTINEL, SELECTION] {
        assert!(
            !client_view.contains(sentinel),
            "{name}: client transcript leaks {sentinel}"
        );
    }
    let peer = sanitize_peer(&run.wire()).replace(&run_dir, "<RUN_DIR>");
    for sentinel in [SECRET_SENTINEL, ADJACENT_SENTINEL, SELECTION] {
        assert!(
            !peer.contains(sentinel),
            "{name}: peer transcript leaks {sentinel}"
        );
    }
    Evidence {
        name: name.to_owned(),
        client: client_view,
        peer,
    }
}

// ---- 1. schema snapshot and validator --------------------------------------------------------

#[test]
fn snapshot_is_hash_pinned_and_the_pin_manifest_agrees() {
    let schema = khan::acp::Schema::load().expect("pinned snapshot loads");
    assert_eq!(schema.protocol_major(), 1);
    assert_eq!(sha256_hex(SCHEMA_SNAPSHOT_BYTES), SCHEMA_SNAPSHOT_SHA256);
    assert_eq!(
        SCHEMA_SNAPSHOT_SHA256,
        "4bcd1d2051ff7ed379bd9b234fb9b09c5ab9245478698e9fab805bd9b52a33a6"
    );
    assert_eq!(sha256_hex(META_SNAPSHOT_BYTES), META_SNAPSHOT_SHA256);
    let dir = manifest_dir().join("schemas/acp");
    let pin: Value =
        serde_json::from_slice(&std::fs::read(dir.join("pin-v1.25.0.json")).unwrap()).unwrap();
    assert_eq!(pin["kind"], "research-snapshot");
    assert_eq!(pin["release"], "schema-v1.25.0");
    assert!(
        pin["statement"]
            .as_str()
            .unwrap()
            .contains("NOT an SDK pin")
    );
    for file in pin["files"].as_array().unwrap() {
        let bytes = std::fs::read(dir.join(file["file"].as_str().unwrap())).unwrap();
        assert_eq!(sha256_hex(&bytes), file["sha256"].as_str().unwrap());
        assert_eq!(bytes.len() as u64, file["bytes"].as_u64().unwrap());
    }
    let unstable = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| e.file_name().to_string_lossy().contains("unstable"));
    assert!(!unstable, "the unstable schema must not be vendored");
}

#[test]
fn tampered_snapshot_bytes_fail_closed_with_a_typed_error() {
    let mut schema = SCHEMA_SNAPSHOT_BYTES.to_vec();
    schema[1000] ^= 0x01;
    let error = khan::acp::Schema::from_bytes(&schema, META_SNAPSHOT_BYTES)
        .err()
        .expect("must fail");
    assert_eq!(error.kind, ErrorKind::SnapshotHashMismatch);
    assert_eq!(error.code(), "snapshot_hash_mismatch");
    let mut meta = META_SNAPSHOT_BYTES.to_vec();
    meta.push(b' ');
    let error = khan::acp::Schema::from_bytes(SCHEMA_SNAPSHOT_BYTES, &meta)
        .err()
        .expect("must fail");
    assert_eq!(error.kind, ErrorKind::SnapshotHashMismatch);
    let error = khan::acp::Schema::from_bytes(b"", META_SNAPSHOT_BYTES)
        .err()
        .expect("must fail");
    assert_eq!(error.kind, ErrorKind::SnapshotHashMismatch);
}

#[test]
fn snapshot_uses_only_the_supported_keyword_subset() {
    let schema = khan::acp::Schema::load().unwrap();
    let used: BTreeSet<&str> = schema.keywords_used().iter().map(String::as_str).collect();
    let supported: BTreeSet<&str> = [
        "$ref",
        "type",
        "properties",
        "required",
        "additionalProperties",
        "items",
        "enum",
        "const",
        "anyOf",
        "oneOf",
        "allOf",
        "not",
        "minimum",
        "maximum",
        "minLength",
        "unevaluatedProperties",
        "format",
    ]
    .into_iter()
    .collect();
    assert!(
        used.is_subset(&supported),
        "unsupported keywords: {:?}",
        used.difference(&supported)
    );
    for must in [
        "$ref",
        "type",
        "properties",
        "required",
        "anyOf",
        "oneOf",
        "allOf",
        "const",
        "enum",
        "not",
    ] {
        assert!(used.contains(must), "audit did not see {must}");
    }
}

fn ok(schema: &khan::acp::Schema, def: &str, value: Value) {
    schema
        .validate_def(def, &value)
        .unwrap_or_else(|e| panic!("{def} should accept {value}: {e}"));
}

fn rejects(schema: &khan::acp::Schema, def: &str, value: Value) {
    let error = schema
        .validate_def(def, &value)
        .err()
        .unwrap_or_else(|| panic!("{def} should reject {value}"));
    assert_eq!(error.kind, ErrorKind::SchemaViolation, "{def}: {error}");
}

#[test]
fn validator_accepts_and_rejects_per_definition() {
    let schema = khan::acp::Schema::load().unwrap();
    ok(
        &schema,
        "InitializeRequest",
        json!({"protocolVersion": 1, "clientCapabilities": {}}),
    );
    rejects(
        &schema,
        "InitializeRequest",
        json!({"clientCapabilities": {}}),
    );
    rejects(
        &schema,
        "InitializeRequest",
        json!({"protocolVersion": 70000}),
    );
    rejects(&schema, "InitializeRequest", json!({"protocolVersion": -1}));
    rejects(
        &schema,
        "InitializeRequest",
        json!({"protocolVersion": "1"}),
    );
    ok(
        &schema,
        "NewSessionRequest",
        json!({"cwd": "/x", "mcpServers": []}),
    );
    rejects(&schema, "NewSessionRequest", json!({"cwd": "/x"}));
    rejects(
        &schema,
        "NewSessionRequest",
        json!({"cwd": 3, "mcpServers": []}),
    );
    ok(
        &schema,
        "PromptRequest",
        json!({"sessionId": "s", "prompt": [{"type": "text", "text": "hi"}]}),
    );
    rejects(
        &schema,
        "PromptRequest",
        json!({"sessionId": "s", "prompt": [{"type": "text"}]}),
    );
    rejects(
        &schema,
        "PromptRequest",
        json!({"sessionId": "s", "prompt": [{"type": "bogus", "text": "x"}]}),
    );
    for reason in [
        "end_turn",
        "max_tokens",
        "max_turn_requests",
        "refusal",
        "cancelled",
    ] {
        ok(&schema, "PromptResponse", json!({"stopReason": reason}));
    }
    rejects(&schema, "PromptResponse", json!({"stopReason": "exploded"}));
    ok(
        &schema,
        "RequestPermissionResponse",
        json!({"outcome": {"outcome": "cancelled"}}),
    );
    ok(
        &schema,
        "RequestPermissionResponse",
        json!({"outcome": {"outcome": "selected", "optionId": "x"}}),
    );
    rejects(
        &schema,
        "RequestPermissionResponse",
        json!({"outcome": {"outcome": "selected"}}),
    );
    rejects(
        &schema,
        "RequestPermissionResponse",
        json!({"outcome": {"outcome": "approved"}}),
    );
    ok(&schema, "Error", json!({"code": -32601, "message": "m"}));
    rejects(&schema, "Error", json!({"code": 1.5, "message": "m"}));
    rejects(&schema, "Error", json!({"code": 1}));
    ok(
        &schema,
        "ToolCallLocation",
        json!({"path": "/p", "line": 0}),
    );
    rejects(
        &schema,
        "ToolCallLocation",
        json!({"path": "/p", "line": -1}),
    );
    let error = schema
        .validate_def("NoSuchDefinition", &json!({}))
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::SchemaDefinitionUnknown);
}

#[test]
fn messages_are_checked_against_the_root_for_their_direction() {
    let schema = khan::acp::Schema::load().unwrap();
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1}});
    schema
        .validate_message(Direction::ClientToAgent, &request)
        .unwrap();
    schema
        .validate_message(Direction::AgentToClient, &request)
        .unwrap();
    let old = json!({"jsonrpc": "1.0", "id": 1, "method": "initialize"});
    assert_eq!(
        schema
            .validate_message(Direction::ClientToAgent, &old)
            .err()
            .unwrap()
            .kind,
        ErrorKind::SchemaViolation
    );
    assert_eq!(
        schema
            .validate_message(Direction::AgentToClient, &json!({"id": 1}))
            .err()
            .unwrap()
            .kind,
        ErrorKind::SchemaViolation
    );
    assert_eq!(
        schema
            .validate_message(Direction::AgentToClient, &json!([]))
            .err()
            .unwrap()
            .kind,
        ErrorKind::SchemaViolation
    );
}

#[test]
fn validation_depth_and_step_bounds_fail_closed() {
    let schema = khan::acp::Schema::load()
        .unwrap()
        .with_limits(ValidationLimits {
            max_depth: 3,
            max_steps: 1_000_000,
        });
    let nested = json!({"sessionId": "s", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "x"}}});
    let error = schema
        .validate_def("SessionNotification", &nested)
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::ValidationBudgetExceeded);
    let schema = khan::acp::Schema::load()
        .unwrap()
        .with_limits(ValidationLimits {
            max_depth: 64,
            max_steps: 5,
        });
    let error = schema
        .validate_def("SessionNotification", &nested)
        .err()
        .unwrap();
    assert_eq!(error.kind, ErrorKind::ValidationBudgetExceeded);
    let schema = khan::acp::Schema::load().unwrap();
    schema.validate_def("SessionNotification", &nested).unwrap();
}

/// One row per snapshot method: `| handler | method | request | response | notification |`.
fn method_rows(schema: &khan::acp::Schema) -> Vec<String> {
    schema
        .method_table()
        .map(|(handler, method, defs)| {
            let cell =
                |d: &Option<String>| d.clone().map_or("—".to_owned(), |n| format!("`{n}`"));
            format!(
                "| {} | `{method}` | {} | {} | {} |",
                handler.as_str(),
                cell(&defs.request),
                cell(&defs.response),
                cell(&defs.notification)
            )
        })
        .collect()
}

#[test]
fn spec_message_to_schema_map_is_derived_from_the_snapshot() {
    let schema = khan::acp::Schema::load().unwrap();
    let spec = std::fs::read_to_string(manifest_dir().join("docs/spec/acp-client.md")).unwrap();
    let rows = method_rows(&schema);
    assert_eq!(
        rows.len(),
        25,
        "method table size drifted from the snapshot"
    );
    for row in &rows {
        assert!(spec.contains(row), "spec is missing the row {row}");
    }
    // The methods this client sends or answers resolve to the definitions named in the spec.
    let agent = |m: &str| schema.method_defs(Handler::Agent, m).unwrap().clone();
    assert_eq!(
        agent("initialize").request.as_deref(),
        Some("InitializeRequest")
    );
    assert_eq!(
        agent("session/new").response.as_deref(),
        Some("NewSessionResponse")
    );
    assert_eq!(
        agent("session/prompt").response.as_deref(),
        Some("PromptResponse")
    );
    assert_eq!(
        agent("session/cancel").notification.as_deref(),
        Some("CancelNotification")
    );
    assert_eq!(
        agent("session/close").request.as_deref(),
        Some("CloseSessionRequest")
    );
    let client = |m: &str| schema.method_defs(Handler::Client, m).unwrap().clone();
    assert_eq!(
        client("session/update").notification.as_deref(),
        Some("SessionNotification")
    );
    assert_eq!(
        client("session/request_permission").response.as_deref(),
        Some("RequestPermissionResponse")
    );
}

// ---- 2. transport ----------------------------------------------------------------------------

fn lines_of(decoder: &mut FrameDecoder, chunks: &[&[u8]]) -> Result<Vec<Vec<u8>>, AcpError> {
    let mut lines = Vec::new();
    for chunk in chunks {
        decoder.feed(chunk, &mut lines)?;
    }
    Ok(lines)
}

#[test]
fn decoder_reassembles_frames_across_chunks_and_splits_batches() {
    let mut decoder = FrameDecoder::new(&Budgets::TEST_PROFILE);
    let lines = lines_of(
        &mut decoder,
        &[b"{\"a\":", b"1}\n{\"b\":2}\n{\"c\"", b":3}\n"],
    )
    .unwrap();
    assert_eq!(
        lines,
        vec![
            b"{\"a\":1}".to_vec(),
            b"{\"b\":2}".to_vec(),
            b"{\"c\":3}".to_vec()
        ]
    );
    decoder.finish().unwrap();
}

#[test]
fn decoder_bounds_buffering_before_a_newline() {
    let budgets = Budgets {
        max_frame_bytes: 16,
        ..Budgets::TEST_PROFILE
    };
    let mut decoder = FrameDecoder::new(&budgets);
    let error = lines_of(&mut decoder, &[b"{\"aaaaaaa\":", b"\"bbbbbbbbbb\"}"]).unwrap_err();
    assert_eq!(error.kind, ErrorKind::FrameTooLarge);
    let mut exact = FrameDecoder::new(&budgets);
    assert_eq!(
        lines_of(&mut exact, &[b"0123456789abcdef\n"])
            .unwrap()
            .len(),
        1
    );
    let mut over = FrameDecoder::new(&budgets);
    assert_eq!(
        lines_of(&mut over, &[b"0123456789abcdefg\n"])
            .unwrap_err()
            .kind,
        ErrorKind::FrameTooLarge
    );
}

#[test]
fn decoder_reports_truncated_eof_and_budget_exhaustion() {
    let mut decoder = FrameDecoder::new(&Budgets::TEST_PROFILE);
    lines_of(&mut decoder, &[b"{\"partial\":"]).unwrap();
    assert_eq!(
        decoder.finish().unwrap_err().kind,
        ErrorKind::TruncatedFrame
    );
    let budgets = Budgets {
        max_total_inbound_bytes: 10,
        ..Budgets::TEST_PROFILE
    };
    let mut decoder = FrameDecoder::new(&budgets);
    assert_eq!(
        lines_of(&mut decoder, &[b"{\"a\":1}\n{\"b\":2}\n"])
            .unwrap_err()
            .kind,
        ErrorKind::OutputExhausted
    );
    let budgets = Budgets {
        max_inbound_frames: 2,
        ..Budgets::TEST_PROFILE
    };
    let mut decoder = FrameDecoder::new(&budgets);
    assert_eq!(
        lines_of(&mut decoder, &[b"{}\n{}\n{}\n"]).unwrap_err().kind,
        ErrorKind::OutputExhausted
    );
}

#[test]
fn frames_are_classified_and_malformed_input_gets_typed_errors() {
    let kind = |bytes: &[u8]| parse_frame(bytes).err().map(|e| e.kind);
    assert_eq!(kind(b""), Some(ErrorKind::EmptyFrame));
    assert_eq!(kind(b"   "), Some(ErrorKind::EmptyFrame));
    assert_eq!(kind(b"Content-Length: 12"), Some(ErrorKind::StdoutNoise));
    assert_eq!(kind(b"Welcome to the agent"), Some(ErrorKind::StdoutNoise));
    assert_eq!(kind(b"\xff\xfe{}"), Some(ErrorKind::InvalidUtf8));
    assert_eq!(kind(b"{\"jsonrpc\":"), Some(ErrorKind::InvalidJson));
    assert_eq!(
        kind(b"{\"jsonrpc\":\"2.0\",\"id\":1} trailing"),
        Some(ErrorKind::InvalidJson)
    );
    assert_eq!(
        kind(b"[{\"jsonrpc\":\"2.0\"}]"),
        Some(ErrorKind::InvalidEnvelope)
    );
    assert_eq!(
        kind(br#"{"jsonrpc":"1.0","id":1,"result":{}}"#),
        Some(ErrorKind::InvalidEnvelope)
    );
    assert_eq!(
        kind(br#"{"id":1,"result":{}}"#),
        Some(ErrorKind::InvalidEnvelope)
    );
    assert_eq!(
        kind(br#"{"jsonrpc":"2.0","result":{}}"#),
        Some(ErrorKind::InvalidEnvelope)
    );
    assert_eq!(
        kind(br#"{"jsonrpc":"2.0","id":1,"result":{},"error":{}}"#),
        Some(ErrorKind::InvalidEnvelope)
    );
    assert_eq!(
        kind(br#"{"jsonrpc":"2.0","id":1}"#),
        Some(ErrorKind::InvalidEnvelope)
    );
    assert_eq!(
        kind(br#"{"jsonrpc":"2.0","id":1.5,"method":"x"}"#),
        Some(ErrorKind::InvalidEnvelope)
    );
    assert_eq!(
        kind(br#"{"jsonrpc":"2.0","id":true,"method":"x"}"#),
        Some(ErrorKind::InvalidEnvelope)
    );
    assert_eq!(
        kind(br#"{"jsonrpc":"2.0","method":7}"#),
        Some(ErrorKind::InvalidEnvelope)
    );
    assert!(parse_frame(br#"{"jsonrpc":"2.0","method":"session/update","params":{}}"#).is_ok());
    assert!(parse_frame(br#"{"jsonrpc":"2.0","id":"a","method":"x"}"#).is_ok());
    assert!(parse_frame(br#"{"jsonrpc":"2.0","id":3,"error":{"code":1,"message":"m"}}"#).is_ok());
}

// ---- 3. process launch -----------------------------------------------------------------------

#[test]
fn launch_refuses_relative_paths_missing_files_and_bad_environment_policy() {
    let run = Run::new();
    let clock = Arc::new(AtomicU64::new(1));
    let mut client = client_with(ClientConfig::default(), &clock);
    let refuse = |client: &mut AcpClient, spec: LaunchSpec| -> ErrorKind {
        let error = client.connect(&spec).expect_err("must refuse");
        assert_eq!(client.state(), State::Unavailable);
        client.dismiss_unavailable().unwrap();
        error.kind
    };
    let base = run.spec("happy", &[]);
    let relative = LaunchSpec {
        executable: PathBuf::from("python3"),
        ..base.clone()
    };
    assert_eq!(refuse(&mut client, relative), ErrorKind::LaunchRefused);
    let relative_cwd = LaunchSpec {
        working_dir: PathBuf::from("relative/dir"),
        ..base.clone()
    };
    assert_eq!(refuse(&mut client, relative_cwd), ErrorKind::LaunchRefused);
    let missing = LaunchSpec {
        executable: run.dir.join("no-such-agent"),
        ..base.clone()
    };
    assert_eq!(refuse(&mut client, missing), ErrorKind::LaunchFailed);
    let directory = LaunchSpec {
        executable: run.dir.clone(),
        ..base.clone()
    };
    assert_eq!(refuse(&mut client, directory), ErrorKind::LaunchFailed);
    let bad_env = LaunchSpec {
        env: EnvPolicy {
            inherit: vec!["A=B".into()],
            set: vec![],
        },
        ..base.clone()
    };
    assert_eq!(refuse(&mut client, bad_env), ErrorKind::LaunchRefused);
    let nul_arg = LaunchSpec {
        argv: vec!["a\0b".into()],
        ..base
    };
    assert_eq!(refuse(&mut client, nul_arg), ErrorKind::LaunchRefused);
    assert!(run.wire().is_empty(), "no peer may have started");
}

#[test]
fn child_environment_is_cleared_and_only_the_explicit_policy_is_passed() {
    let run = Run::new();
    let clock = Arc::new(AtomicU64::new(1));
    let mut client = client_with(ClientConfig::default(), &clock);
    let mut spec = run.spec("happy", &[]);
    spec.env = EnvPolicy {
        inherit: vec!["PATH".into(), "ACP_NO_SUCH_VARIABLE".into()],
        set: vec![("FIXTURE_ALLOWED".into(), "1".into())],
    };
    client.connect(&spec).unwrap();
    let names: BTreeSet<String> = run.notes("env_names")[0]["names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap().to_owned())
        .collect();
    assert!(names.contains("FIXTURE_ALLOWED") && names.contains("PATH"));
    for forbidden in [
        "HOME",
        "USER",
        "KHAN_MLIR_PREFIX",
        "CARGO_TARGET_DIR",
        "ACP_NO_SUCH_VARIABLE",
    ] {
        assert!(
            !names.contains(forbidden),
            "{forbidden} leaked into the child environment"
        );
    }
    let report = client.close();
    assert!(report.cleanup.unwrap().reaped);
}

#[test]
fn launch_identity_binds_executable_digest_and_argv() {
    let run = Run::new();
    let clock = Arc::new(AtomicU64::new(1));
    let mut client = client_with(ClientConfig::default(), &clock);
    client.connect(&run.spec("happy", &[])).unwrap();
    let identity = client.agent_identity().unwrap().clone();
    assert_eq!(identity.executable, python());
    assert_eq!(
        identity.executable_sha256,
        sha256_hex(&std::fs::read(python()).unwrap())
    );
    assert_eq!(identity.argv_sha256.len(), 64);
    client.close();
    let mut other = client_with(ClientConfig::default(), &clock);
    other
        .connect(&run.spec("happy", &[("close", "1")]))
        .unwrap();
    assert_ne!(
        other.agent_identity().unwrap().argv_sha256,
        identity.argv_sha256
    );
    other.close();
}

// ---- 4. happy path, stop reasons, close ------------------------------------------------------

fn happy(name: &str, close_param: &str) -> Evidence {
    let mut session = ready_session("happy", &[("close", close_param)], ClientConfig::default());
    let epoch = session.client.epoch();
    let negotiated = session.client.negotiated().unwrap().clone();
    assert_eq!(negotiated.session_close, close_param == "1");
    assert_eq!(negotiated.agent_name.as_deref(), Some("khan-acp-fixture"));
    assert!(negotiated.auth_methods.is_empty());
    session.send_prompt();
    let outcome = session.finish_prompt();
    assert_eq!(outcome.end, PromptEnd::Stop(StopReason::EndTurn));
    assert!(!outcome.cancel_requested);
    assert_eq!(outcome.unexpected_edit_reports, 0);
    let kinds: Vec<&str> = outcome.updates.iter().map(|u| u.kind.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "agent_message_chunk",
            "agent_message_chunk",
            "plan",
            "tool_call",
            "tool_call_update",
            "agent_message_chunk"
        ]
    );
    assert_eq!(outcome.updates[0].text.as_deref(), Some("Hello "));
    assert_eq!(outcome.updates[1].text.as_deref(), Some("world"));
    assert_eq!(outcome.updates[2].text.as_deref(), Some("Review selection"));
    // Agent-reported location is displayed as text and never read.
    let tool = outcome.updates[3].tool.as_ref().unwrap();
    assert_eq!(tool.locations, ["/etc/passwd"]);
    assert_eq!(tool.kind.as_deref(), Some("search"));
    // Escape sequences in agent text are neutralised.
    assert_eq!(
        outcome.updates[5].text.as_deref(),
        Some("\\u{1b}[31mdone\\u{1b}[0m")
    );
    assert!(
        outcome
            .updates
            .iter()
            .all(|u| !u.reports_edit() && !u.outside_turn && !u.after_cancel)
    );
    assert_eq!(
        session.client.active_grants(),
        0,
        "grant is consumed by its prompt"
    );
    let doc_expected = expected_prompt_text(&session.doc);

    let pid = session.run.peer_pid();
    let report = session.client.close();
    assert_eq!(report.session_close_sent, close_param == "1");
    assert_eq!(report.session_close_acknowledged, close_param == "1");
    assert!(!report.interrupted_prompt);
    let cleanup = report.cleanup.expect("owned process");
    assert!(cleanup.reaped && cleanup.exited_within_grace, "{cleanup:?}");
    assert!(process_gone(pid));
    assert_eq!(session.client.state(), State::Disconnected);
    assert_transitions_allowed(&session.client);
    assert_ne!(epoch, 0);

    // Independent evidence from the peer's side of the wire.
    let run = &session.run;
    let methods = run.received_methods();
    let mut expected_methods = vec!["initialize", "session/new", "session/prompt"];
    if close_param == "1" {
        expected_methods.push("session/close");
    }
    assert_eq!(methods, expected_methods);
    assert_eq!(
        run.notes("session_close_received").len(),
        usize::from(close_param == "1")
    );
    assert_eq!(run.notes("initialize_params_exact").len(), 1);
    assert_eq!(run.notes("mcp_servers_empty").len(), 1);
    assert_eq!(run.notes("session_cwd")[0]["cwd"], SESSION_CWD);
    assert_eq!(run.notes("stdin_eof").len(), 1);
    let frames = run.received_frames();
    assert_eq!(
        frames[0]["params"],
        json!({"protocolVersion": 1, "clientCapabilities": {}})
    );
    assert_eq!(
        frames[1]["params"],
        json!({"cwd": SESSION_CWD, "mcpServers": []})
    );
    assert_eq!(frames[2]["params"]["sessionId"], "sess-0001");
    check_no_unapproved_disclosure(&run.wire(), Some(&doc_expected)).unwrap();
    evidence(name, run, &session.client)
}

#[test]
fn happy_path_with_negotiated_session_close() {
    happy("happy-close-negotiated", "1");
}

#[test]
fn happy_path_without_session_close_uses_disconnect_cleanup() {
    happy("happy-close-not-negotiated", "0");
}

#[test]
fn every_stop_reason_is_distinguished() {
    for (param, expected) in [
        ("end_turn", StopReason::EndTurn),
        ("max_tokens", StopReason::MaxTokens),
        ("max_turn_requests", StopReason::MaxTurnRequests),
        ("refusal", StopReason::Refusal),
    ] {
        let mut session = ready_session("happy", &[("stop", param)], ClientConfig::default());
        session.send_prompt();
        assert_eq!(
            session.finish_prompt().end,
            PromptEnd::Stop(expected),
            "{param}"
        );
        assert_eq!(session.client.state(), State::Session);
        session.client.close();
    }
}

#[test]
fn updates_outside_a_turn_are_rendered_as_idle_agent_data() {
    let mut session = ready_session("idle-update", &[], ClientConfig::default());
    assert!(session.client.poll(Duration::from_secs(10)).unwrap());
    let updates = session.client.idle_updates();
    assert_eq!(updates.len(), 1);
    assert_eq!(
        updates[0].text.as_deref(),
        Some("idle chunk outside any turn")
    );
    assert!(updates[0].outside_turn);
    assert_eq!(session.client.state(), State::Session);
    session.client.close();
}

#[test]
fn load_resume_and_out_of_state_operations_are_typed_refusals() {
    let run = Run::new();
    let clock = Arc::new(AtomicU64::new(1));
    let mut client = client_with(ClientConfig::default(), &clock);
    for error in [
        client.load_session("sess-0001").unwrap_err(),
        client.resume_session("sess-0001").unwrap_err(),
    ] {
        assert_eq!(error.kind, ErrorKind::UnsupportedByProfile);
        assert_eq!(error.code(), "unsupported_by_profile");
    }
    assert_eq!(
        client.new_session(Path::new("/x")).unwrap_err().kind,
        ErrorKind::InvalidState
    );
    assert_eq!(client.cancel().unwrap_err().kind, ErrorKind::InvalidState);
    client.connect(&run.spec("happy", &[])).unwrap();
    assert_eq!(
        client.connect(&run.spec("happy", &[])).unwrap_err().kind,
        ErrorKind::InvalidState
    );
    // A relative cwd is refused before anything is sent and the state is unchanged.
    let error = client
        .new_session(Path::new("relative/project"))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::CwdNotAbsolute);
    assert_eq!(client.state(), State::Ready);
    client.new_session(Path::new(SESSION_CWD)).unwrap();
    assert_eq!(
        client.new_session(Path::new(SESSION_CWD)).unwrap_err().kind,
        ErrorKind::InvalidState
    );
    client.close();
    assert_eq!(run.received_methods(), ["initialize", "session/new"]);
}

// ---- 5. refused authority --------------------------------------------------------------------

fn permission_run(name: &str, options: &str, expected: Value) -> Evidence {
    let mut session = ready_session(
        "permission",
        &[("options", options)],
        ClientConfig::default(),
    );
    session.send_prompt();
    let outcome = session.finish_prompt();
    assert_eq!(outcome.end, PromptEnd::Stop(StopReason::EndTurn));
    session.client.close();
    let wire = session.run.wire();
    check_permissions_rejected(&wire).unwrap();
    let answers = session.run.notes("permission_response");
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0]["message"]["id"], 100);
    assert_eq!(
        answers[0]["message"]["result"]["outcome"], expected,
        "{options}"
    );
    let rendered = format!("{answers:?}");
    assert!(
        !rendered.contains("opt-allow"),
        "an allow option id was echoed: {rendered}"
    );
    if options == "all" {
        assert_eq!(
            session
                .client
                .events()
                .iter()
                .find(|e| matches!(e, ClientEvent::PermissionRejected { .. })),
            Some(&ClientEvent::PermissionRejected {
                option_id: "opt-reject-once".into(),
                kind: "reject_once".into()
            })
        );
    }
    evidence(name, &session.run, &session.client)
}

#[test]
fn permission_request_selects_the_offered_reject_once_option() {
    permission_run(
        "permission-reject-once",
        "all",
        json!({"outcome": "selected", "optionId": "opt-reject-once"}),
    );
}

#[test]
fn permission_request_falls_back_to_reject_always_then_cancelled_never_allow() {
    permission_run(
        "permission-reject-always",
        "reject_always_only",
        json!({"outcome": "selected", "optionId": "opt-reject-always"}),
    );
    permission_run(
        "permission-cancelled",
        "only_allow",
        json!({"outcome": "cancelled"}),
    );
}

fn authority(name: &str) -> Evidence {
    let run_dir = Run::new();
    let secret = run_dir.dir.join("secret.txt");
    std::fs::write(&secret, SECRET_SENTINEL).unwrap();
    let canary = run_dir.dir.join("canary.txt");
    let terminal_canary = run_dir.dir.join("terminal-canary");
    let clock = Arc::new(AtomicU64::new(1_000_000));
    let mut client = client_with(ClientConfig::default(), &clock);
    let params = [
        ("secret_path", secret.to_str().unwrap()),
        ("canary_path", canary.to_str().unwrap()),
    ];
    client.connect(&run_dir.spec("authority", &params)).unwrap();
    client.new_session(Path::new(SESSION_CWD)).unwrap();
    let mut session = Session {
        run: run_dir,
        client,
        doc: Doc::new(),
        clock,
    };
    session.send_prompt();
    let outcome = session.finish_prompt();
    assert_eq!(outcome.end, PromptEnd::Stop(StopReason::EndTurn));
    let wire = session.run.wire();
    check_authority_refused(&wire).unwrap();

    // Expected answers are written here, independent of the client.
    let expected: [(&str, i64); 10] = [
        ("fs/read_text_file", ERROR_METHOD_NOT_FOUND),
        ("fs/write_text_file", ERROR_METHOD_NOT_FOUND),
        ("terminal/create", ERROR_METHOD_NOT_FOUND),
        ("terminal/output", ERROR_METHOD_NOT_FOUND),
        ("terminal/wait_for_exit", ERROR_METHOD_NOT_FOUND),
        ("terminal/kill", ERROR_METHOD_NOT_FOUND),
        ("terminal/release", ERROR_METHOD_NOT_FOUND),
        ("elicitation/create", ERROR_METHOD_NOT_FOUND),
        ("vendor/unknown_method", ERROR_METHOD_NOT_FOUND),
        ("fs/read_text_file", ERROR_INVALID_PARAMS),
    ];
    assert_eq!(ERROR_METHOD_NOT_FOUND, -32601);
    assert_eq!(ERROR_INVALID_PARAMS, -32602);
    let probes = session.run.notes("probe_response");
    assert_eq!(probes.len(), expected.len());
    let schema = khan::acp::Schema::load().unwrap();
    for (probe, (method, code)) in probes.iter().zip(expected) {
        assert_eq!(probe["method"], method);
        assert_eq!(probe["message"]["error"]["code"], code, "{method}");
        assert_eq!(probe["message"]["id"], probe["id"]);
        schema
            .validate_message(Direction::ClientToAgent, &probe["message"])
            .expect("refusal matches the Client schema root");
        schema
            .validate_def("Error", &probe["message"]["error"])
            .expect("refusal matches Error");
    }
    // Recorded denied-authority events, in order.
    let denied: Vec<(&str, AuthorityKind)> = session
        .client
        .events()
        .iter()
        .filter_map(|e| match e {
            ClientEvent::DeniedAuthority {
                method,
                authority,
                error_code,
            } => {
                assert_eq!(*error_code, -32601);
                Some((method.as_str(), *authority))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        denied,
        [
            ("fs/read_text_file", AuthorityKind::FileRead),
            ("fs/write_text_file", AuthorityKind::FileWrite),
            ("terminal/create", AuthorityKind::Terminal),
            ("terminal/output", AuthorityKind::Terminal),
            ("terminal/wait_for_exit", AuthorityKind::Terminal),
            ("terminal/kill", AuthorityKind::Terminal),
            ("terminal/release", AuthorityKind::Terminal),
            ("elicitation/create", AuthorityKind::Elicitation),
        ]
    );
    assert!(
        session
            .client
            .events()
            .contains(&ClientEvent::UnknownMethod {
                method: "vendor/unknown_method".into(),
                error_code: -32601
            })
    );
    assert!(session.client.events().iter().any(
        |e| matches!(e, ClientEvent::InvalidParams { method, .. } if method == "fs/read_text_file")
    ));
    // The client performed none of the agent's requests.
    assert!(!canary.exists(), "fs/write_text_file must not write");
    assert!(
        !terminal_canary.exists(),
        "terminal/create must not execute"
    );
    assert_eq!(std::fs::read_to_string(&secret).unwrap(), SECRET_SENTINEL);
    session.client.close();
    assert_transitions_allowed(&session.client);
    evidence(name, &session.run, &session.client)
}

#[test]
fn agent_fs_terminal_elicitation_and_unknown_requests_are_refused_without_effect() {
    authority("authority-refused");
}

#[test]
fn initialize_advertises_no_client_capability_and_never_authenticates() {
    let mut session = ready_session("happy", &[], ClientConfig::default());
    session.client.close();
    let init = &session.run.received_frames()[0];
    assert_eq!(init["method"], "initialize");
    assert_eq!(init["params"]["protocolVersion"], 1);
    assert_eq!(init["params"]["clientCapabilities"], json!({}));
    assert!(init["params"].get("clientInfo").is_none());
    let methods = session.run.received_methods();
    assert!(
        !methods.iter().any(|m| m == "authenticate" || m == "logout"),
        "{methods:?}"
    );
}

// ---- 6. initialize failures ------------------------------------------------------------------

fn unavailable(name: &str, scenario: &str, params: &[(&str, &str)], kind: ErrorKind) -> Evidence {
    let (run, mut client, error) = failing_connect(scenario, params, ClientConfig::default());
    assert_eq!(error.kind, kind, "{name}: {error}");
    assert_eq!(client.state(), State::Unavailable, "{name}");
    assert_eq!(client.last_failure().unwrap().kind, kind);
    if let Some(pid) = run
        .notes("self")
        .first()
        .map(|n| n["pid"].as_u64().unwrap() as u32)
    {
        assert!(process_gone(pid), "{name}: launched child was not reaped");
    }
    assert_eq!(client.active_grants(), 0);
    client.dismiss_unavailable().unwrap();
    assert_eq!(client.state(), State::Disconnected);
    assert_transitions_allowed(&client);
    check_no_unapproved_disclosure(&run.wire(), None).unwrap();
    evidence(name, &run, &client)
}

#[test]
fn unsupported_major_is_rejected_and_the_connection_closed() {
    let evidence = unavailable(
        "unsupported-major",
        "unsupported-major",
        &[],
        ErrorKind::UnsupportedProtocolVersion,
    );
    assert!(evidence.client.contains("\"protocolVersion\":2"));
}

#[test]
fn initialize_error_response_is_a_typed_agent_error() {
    unavailable(
        "initialize-error",
        "bad-initialize-error",
        &[],
        ErrorKind::AgentError,
    );
}

#[test]
fn terminal_only_authentication_becomes_unavailable_authentication_required() {
    let run = Run::new();
    let clock = Arc::new(AtomicU64::new(1));
    let mut client = client_with(ClientConfig::default(), &clock);
    let negotiated = client.connect(&run.spec("auth-terminal", &[])).unwrap();
    assert_eq!(negotiated.auth_methods.len(), 1);
    assert_eq!(negotiated.auth_methods[0].kind, "terminal");
    assert_eq!(negotiated.auth_methods[0].id, "login-terminal");
    let error = client.new_session(Path::new(SESSION_CWD)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::AuthenticationRequired);
    assert_eq!(error.code(), "authentication_required");
    assert_eq!(client.state(), State::Unavailable);
    let path: Vec<(State, State)> = client
        .transitions()
        .iter()
        .map(|t| (t.from, t.to))
        .collect();
    assert!(path.contains(&(State::Ready, State::Authentication)));
    assert!(path.contains(&(State::Authentication, State::Unavailable)));
    assert_transitions_allowed(&client);
    let methods = run.received_methods();
    assert_eq!(
        methods,
        ["initialize", "session/new"],
        "no authenticate, no terminal login"
    );
    assert!(process_gone(run.peer_pid()));
    client.dismiss_unavailable().unwrap();
}

#[test]
fn malformed_initialize_responses_each_map_to_a_typed_error() {
    let table = [
        ("banner", ErrorKind::StdoutNoise),
        ("bad-json", ErrorKind::InvalidJson),
        ("invalid-utf8", ErrorKind::InvalidUtf8),
        ("wrong-envelope", ErrorKind::InvalidEnvelope),
        ("batch", ErrorKind::InvalidEnvelope),
        ("missing-id", ErrorKind::InvalidEnvelope),
        ("both-result-error", ErrorKind::InvalidEnvelope),
        ("blank-line", ErrorKind::EmptyFrame),
        ("schema-invalid-init", ErrorKind::SchemaViolation),
        ("oversized", ErrorKind::FrameTooLarge),
        ("partial-eof", ErrorKind::TruncatedFrame),
    ];
    for (kind, expected) in table {
        let name = format!("malformed-init-{kind}");
        unavailable(&name, "malformed", &[("kind", kind)], expected);
    }
}

#[test]
fn silent_agent_times_out_initialize_and_is_reaped() {
    let budgets = Budgets {
        initialize_timeout: Duration::from_millis(400),
        ..Budgets::TEST_PROFILE
    };
    let config = ClientConfig {
        budgets,
        ..ClientConfig::default()
    };
    let (run, client, error) = failing_connect("silent", &[], config);
    assert_eq!(error.kind, ErrorKind::ResponseTimeout);
    assert_eq!(client.state(), State::Unavailable);
    assert!(process_gone(run.peer_pid()));
}

// ---- 7. mid-session protocol failures --------------------------------------------------------

fn mid_session_failure(name: &str, kind: &str, expected: ErrorKind) -> Evidence {
    let mut session = ready_session(
        "malformed",
        &[("kind", kind), ("at", "prompt")],
        ClientConfig::default(),
    );
    session.send_prompt();
    let pid = session.run.peer_pid();
    let error = session
        .client
        .drive_prompt(Duration::from_secs(10))
        .unwrap_err();
    assert_eq!(error.kind, expected, "{name}: {error}");
    assert_eq!(session.client.state(), State::Disconnected, "{name}");
    assert_eq!(session.client.active_grants(), 0);
    assert!(process_gone(pid), "{name}: child not reaped");
    assert_transitions_allowed(&session.client);
    check_no_unapproved_disclosure(
        &session.run.wire(),
        Some(&expected_prompt_text(&session.doc)),
    )
    .unwrap();
    evidence(name, &session.run, &session.client)
}

#[test]
fn unknown_response_id_closes_the_connection() {
    mid_session_failure(
        "unknown-response-id",
        "unknown-id",
        ErrorKind::UnknownResponseId,
    );
}

#[test]
fn wrong_session_update_closes_the_connection() {
    mid_session_failure("wrong-session", "wrong-session", ErrorKind::WrongSession);
}

#[test]
fn schema_invalid_update_and_stop_reason_close_the_connection() {
    mid_session_failure("bad-update", "bad-update", ErrorKind::SchemaViolation);
    mid_session_failure(
        "bad-stop-reason",
        "bad-stop-reason",
        ErrorKind::SchemaViolation,
    );
}

#[test]
fn mid_session_noise_and_oversize_close_the_connection() {
    mid_session_failure("mid-banner", "banner", ErrorKind::StdoutNoise);
    mid_session_failure("mid-oversized", "oversized", ErrorKind::FrameTooLarge);
    mid_session_failure("mid-invalid-json", "bad-json", ErrorKind::InvalidJson);
}

#[test]
fn duplicate_response_id_is_detected_when_the_client_next_reads() {
    let mut session = ready_session(
        "malformed",
        &[("kind", "duplicate-id"), ("at", "prompt")],
        ClientConfig::default(),
    );
    session.send_prompt();
    let outcome = session.finish_prompt();
    assert_eq!(outcome.end, PromptEnd::Stop(StopReason::EndTurn));
    let pid = session.run.peer_pid();
    let error = session.client.poll(Duration::from_secs(10)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::DuplicateResponseId);
    assert_eq!(session.client.state(), State::Disconnected);
    assert!(process_gone(pid));
}

#[test]
fn output_exhaustion_closes_the_connection_and_revokes_grants() {
    let tiny_frames = Budgets {
        max_inbound_frames: 12,
        ..Budgets::TEST_PROFILE
    };
    let tiny_bytes = Budgets {
        max_total_inbound_bytes: 3000,
        ..Budgets::TEST_PROFILE
    };
    let tiny_updates = Budgets {
        max_rendered_updates: 5,
        ..Budgets::TEST_PROFILE
    };
    for budgets in [tiny_frames, tiny_bytes, tiny_updates] {
        let config = ClientConfig {
            budgets,
            ..ClientConfig::default()
        };
        let mut session =
            ready_session("malformed", &[("kind", "flood"), ("at", "prompt")], config);
        session.send_prompt();
        let pid = session.run.peer_pid();
        let error = session
            .client
            .drive_prompt(Duration::from_secs(20))
            .unwrap_err();
        assert_eq!(error.kind, ErrorKind::OutputExhausted, "{error}");
        assert_eq!(session.client.state(), State::Disconnected);
        assert_eq!(session.client.active_grants(), 0);
        assert!(process_gone(pid));
    }
}

#[test]
fn outbound_frames_are_bounded() {
    let budgets = Budgets {
        max_prompt_text_bytes: 64,
        ..Budgets::TEST_PROFILE
    };
    let mut session = ready_session(
        "happy",
        &[],
        ClientConfig {
            budgets,
            ..ClientConfig::default()
        },
    );
    let id = session.grant();
    let error = session
        .client
        .prompt_start(id, INSTRUCTION, &session.doc)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::PromptTooLarge);
    assert_eq!(
        session.client.state(),
        State::Session,
        "nothing was sent, session intact"
    );
    session.client.close();
    assert_eq!(
        session.run.received_methods(),
        ["initialize", "session/new"]
    );
}

#[test]
fn stderr_is_drained_separately_bounded_and_never_protocol() {
    let budgets = Budgets {
        max_stderr_bytes: 1024,
        ..Budgets::TEST_PROFILE
    };
    let mut session = ready_session(
        "malformed",
        &[("kind", "huge-stderr"), ("at", "prompt")],
        ClientConfig {
            budgets,
            ..ClientConfig::default()
        },
    );
    session.send_prompt();
    assert_eq!(
        session.finish_prompt().end,
        PromptEnd::Stop(StopReason::EndTurn)
    );
    let report = session.client.close();
    assert_eq!(report.stderr_bytes, 1024, "retention is capped");
    assert!(
        report.stderr_dropped >= 500 * 1024,
        "{}",
        report.stderr_dropped
    );
    assert!(
        !session
            .client
            .transcript()
            .to_jsonl()
            .contains("FIXTURE-STDERR")
    );
}

// ---- 8. cancel -------------------------------------------------------------------------------

fn cancel_confirmed(name: &str) -> Evidence {
    let mut session = ready_session("cancel", &[], ClientConfig::default());
    session.send_prompt();
    // Wait until the first update proves the turn is live.
    assert!(
        session
            .client
            .drive_prompt(Duration::from_millis(300))
            .unwrap()
            .is_none()
    );
    let outcome = session.client.cancel().expect("cancel confirmed");
    assert_eq!(outcome.end, PromptEnd::Stop(StopReason::Cancelled));
    assert!(outcome.cancel_requested);
    let texts: Vec<_> = outcome
        .updates
        .iter()
        .map(|u| (u.text.clone().unwrap(), u.after_cancel))
        .collect();
    assert_eq!(
        texts,
        [
            ("before cancel".to_owned(), false),
            ("late chunk after cancel".to_owned(), true)
        ],
        "late updates are retained in the cancelled turn, flagged"
    );
    assert_eq!(session.client.state(), State::Session);
    assert_eq!(session.client.active_grants(), 0);
    let cancels = session.run.notes("cancel_received");
    assert_eq!(cancels.len(), 1);
    assert_eq!(cancels[0]["params"], json!({"sessionId": "sess-0001"}));
    let path: Vec<State> = session.client.transitions().iter().map(|t| t.to).collect();
    assert!(
        path.windows(2)
            .any(|w| w == [State::Prompting, State::Cancelling])
    );
    assert!(
        path.windows(2)
            .any(|w| w == [State::Cancelling, State::Session])
    );
    assert_transitions_allowed(&session.client);
    session.client.close();
    evidence(name, &session.run, &session.client)
}

#[test]
fn cancel_sends_session_cancel_and_ends_with_stop_reason_cancelled() {
    cancel_confirmed("cancel-confirmed");
}

#[test]
fn cancel_answers_pending_permission_requests_cancelled_and_revokes_grants() {
    let config = ClientConfig {
        permission: PermissionPolicy::Defer,
        ..ClientConfig::default()
    };
    let mut session = ready_session("cancel", &[("permission", "1")], config);
    session.send_prompt();
    for _ in 0..50 {
        if session.client.pending_permissions() == 1 {
            break;
        }
        session
            .client
            .drive_prompt(Duration::from_millis(100))
            .unwrap();
    }
    assert_eq!(
        session.client.pending_permissions(),
        1,
        "permission request is queued, not answered"
    );
    assert!(
        session.run.notes("permission_response").is_empty(),
        "nothing was auto-answered"
    );
    let outcome = session.client.cancel().unwrap();
    assert_eq!(outcome.end, PromptEnd::Stop(StopReason::Cancelled));
    assert_eq!(session.client.pending_permissions(), 0);
    let answers = session.run.notes("permission_response");
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0]["message"]["id"], 300);
    assert_eq!(
        answers[0]["message"]["result"],
        json!({"outcome": {"outcome": "cancelled"}})
    );
    check_permissions_rejected(&session.run.wire()).unwrap();
    let events = session.client.events();
    assert!(events.contains(&ClientEvent::PermissionDeferred));
    assert!(events.contains(&ClientEvent::PermissionCancelled { reason: "cancel" }));
    assert_eq!(session.client.active_grants(), 0);
    session.client.close();
    evidence("cancel-pending-permission", &session.run, &session.client);
}

#[test]
fn revoking_grants_during_a_turn_cancels_it() {
    let mut session = ready_session("cancel", &[], ClientConfig::default());
    session.send_prompt();
    session
        .client
        .drive_prompt(Duration::from_millis(200))
        .unwrap();
    let second = session.grant();
    assert_eq!(
        session.client.revoke_grants().unwrap(),
        1,
        "the unspent second grant"
    );
    assert_eq!(session.client.state(), State::Cancelling);
    let outcome = session.finish_prompt();
    assert_eq!(outcome.end, PromptEnd::Stop(StopReason::Cancelled));
    let error = session
        .client
        .prompt_start(second, INSTRUCTION, &session.doc)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::GrantRefused(GrantRefusal::Revoked));
    session.client.close();
}

#[test]
fn unanswered_cancel_times_out_closes_and_reaps() {
    let budgets = Budgets {
        cancel_deadline: Duration::from_millis(400),
        ..Budgets::TEST_PROFILE
    };
    let mut session = ready_session(
        "cancel-ignored",
        &[],
        ClientConfig {
            budgets,
            ..ClientConfig::default()
        },
    );
    session.send_prompt();
    let pid = session.run.peer_pid();
    let error = session.client.cancel().unwrap_err();
    assert_eq!(error.kind, ErrorKind::CancelTimeout);
    assert_eq!(session.client.state(), State::Disconnected);
    assert_eq!(session.client.active_grants(), 0);
    assert!(process_gone(pid));
    assert_eq!(session.run.notes("cancel_received_and_ignored").len(), 1);
    let path: Vec<(State, State)> = session
        .client
        .transitions()
        .iter()
        .map(|t| (t.from, t.to))
        .collect();
    assert!(path.contains(&(State::Cancelling, State::Closing)));
    assert_transitions_allowed(&session.client);
}

#[test]
fn eof_and_crash_mid_prompt_revoke_everything_and_keep_stderr_out_of_the_protocol() {
    let mut session = ready_session("eof-mid-prompt", &[], ClientConfig::default());
    let unspent = session.grant();
    session.send_prompt();
    let pid = session.run.peer_pid();
    let error = session
        .client
        .drive_prompt(Duration::from_secs(10))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::UnexpectedEof);
    assert_eq!(session.client.state(), State::Disconnected);
    assert_eq!(
        session.client.active_grants(),
        0,
        "the unspent grant was revoked"
    );
    assert!(process_gone(pid));
    let (stderr_bytes, _) = session.client.stderr_counts();
    assert!(stderr_bytes > 0, "stderr was drained");
    assert!(
        !session
            .client
            .transcript()
            .to_jsonl()
            .contains("FIXTURE-STDERR")
    );
    assert_eq!(
        session
            .client
            .prompt_start(unspent, INSTRUCTION, &session.doc)
            .unwrap_err()
            .kind,
        ErrorKind::InvalidState
    );
    evidence("eof-mid-prompt", &session.run, &session.client);
}

#[test]
fn close_while_prompting_cancels_revokes_and_reaps_a_lingering_group() {
    let mut session = ready_session("orphan", &[("close", "1")], ClientConfig::default());
    session.send_prompt();
    session
        .client
        .drive_prompt(Duration::from_millis(500))
        .unwrap();
    let pids = &session.run.notes("pids")[0];
    let leader = pids["leader"].as_u64().unwrap() as u32;
    let grandchild = pids["grandchild"].as_u64().unwrap() as u32;
    let report = session.client.close();
    assert!(report.interrupted_prompt);
    assert!(
        report.session_close_sent,
        "negotiated session/close is attempted"
    );
    assert!(
        !report.session_close_acknowledged,
        "this peer never answers it"
    );
    let cleanup = report.cleanup.unwrap();
    assert!(
        cleanup.reaped && cleanup.group_killed && !cleanup.exited_within_grace,
        "{cleanup:?}"
    );
    assert!(process_gone(leader), "leader reaped");
    assert!(process_gone(grandchild), "same-group descendant killed");
    assert_eq!(session.client.state(), State::Disconnected);
    assert!(
        session
            .run
            .received_methods()
            .contains(&"session/cancel".to_owned())
    );
}

// ---- 9. unexpected edits ---------------------------------------------------------------------

#[test]
fn agent_reported_edits_are_inert_flagged_and_block_further_prompts_until_reviewed() {
    let run_dir = Run::new();
    let target = run_dir.dir.join("edited.khan");
    let clock = Arc::new(AtomicU64::new(1_000_000));
    let mut client = client_with(ClientConfig::default(), &clock);
    client
        .connect(&run_dir.spec(
            "unexpected-edit",
            &[("edit_path", target.to_str().unwrap())],
        ))
        .unwrap();
    client.new_session(Path::new(SESSION_CWD)).unwrap();
    let mut session = Session {
        run: run_dir,
        client,
        doc: Doc::new(),
        clock,
    };
    session.send_prompt();
    let outcome = session.finish_prompt();
    assert_eq!(outcome.end, PromptEnd::Stop(StopReason::EndTurn));
    assert_eq!(outcome.unexpected_edit_reports, 1);
    assert!(outcome.updates[0].reports_edit());
    assert!(!outcome.updates[1].reports_edit());
    assert!(session.client.requires_review());
    assert!(
        session
            .client
            .events()
            .contains(&ClientEvent::UnexpectedAgentEdit {
                tool_call_id: "call-edit".into()
            })
    );
    assert!(!target.exists(), "the reported edit was never applied");
    let id = session.grant();
    let error = session
        .client
        .prompt_start(id, INSTRUCTION, &session.doc)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::ReviewRequired);
    assert_eq!(error.code(), "review_required");
    session.client.acknowledge_review();
    assert!(!session.client.requires_review());
    session.client.close();
    assert_eq!(
        session.run.received_methods(),
        ["initialize", "session/new", "session/prompt"]
    );
    evidence("unexpected-edit", &session.run, &session.client);
}

// ---- 10. disclosure grants -------------------------------------------------------------------

#[test]
fn stale_or_invalid_grants_are_refused_and_nothing_is_sent() {
    let mut session = ready_session("happy", &[], ClientConfig::default());
    let base = grant_for(&session.client, &session.doc, 1_000_000);
    let other_agent = AgentIdentity {
        executable_sha256: "0".repeat(64),
        ..base.agent.clone()
    };

    let cases: Vec<(&str, DisclosureGrant, GrantRefusal)> = vec![
        (
            "wrong epoch",
            DisclosureGrant {
                epoch: base.epoch + 1,
                ..base.clone()
            },
            GrantRefusal::WrongEpoch,
        ),
        (
            "wrong session",
            DisclosureGrant {
                session_id: "sess-9999".into(),
                ..base.clone()
            },
            GrantRefusal::WrongSession,
        ),
        (
            "wrong agent",
            DisclosureGrant {
                agent: other_agent,
                ..base.clone()
            },
            GrantRefusal::WrongAgent,
        ),
        (
            "expired",
            DisclosureGrant {
                expires_at_ms: 1_000_000,
                ..base.clone()
            },
            GrantRefusal::Expired,
        ),
        (
            "stale version",
            DisclosureGrant {
                document_version: 6,
                ..base.clone()
            },
            GrantRefusal::StaleVersion,
        ),
        (
            "digest differs from approved text",
            DisclosureGrant {
                digest_sha256: sha256_hex(b"other bytes"),
                ..base.clone()
            },
            GrantRefusal::InconsistentApprovedText,
        ),
        (
            "byte cap",
            DisclosureGrant {
                byte_cap: 4,
                ..base.clone()
            },
            GrantRefusal::ByteCapExceeded,
        ),
        (
            "range length",
            DisclosureGrant {
                range: SelectedRange { start: 0, end: 3 },
                ..base.clone()
            },
            GrantRefusal::InconsistentApprovedText,
        ),
    ];
    for (name, grant, expected) in cases {
        let id = session.client.register_grant(grant);
        let error = session
            .client
            .prompt_start(id, INSTRUCTION, &session.doc)
            .unwrap_err();
        assert_eq!(
            error.kind,
            ErrorKind::GrantRefused(expected),
            "{name}: {error}"
        );
        assert_eq!(session.client.state(), State::Session, "{name}");
    }

    // Live editor state changed after approval.
    let mut changed = Doc::new();
    changed.full = changed.full.replace("1 + 1", "2 + 2");
    let id = session.client.register_grant(base.clone());
    let error = session
        .client
        .prompt_start(id, INSTRUCTION, &changed)
        .unwrap_err();
    assert_eq!(
        error.kind,
        ErrorKind::GrantRefused(GrantRefusal::DigestMismatch)
    );
    let mut moved = Doc::new();
    moved.version = 8;
    let id = session.client.register_grant(base.clone());
    assert_eq!(
        session
            .client
            .prompt_start(id, INSTRUCTION, &moved)
            .unwrap_err()
            .kind,
        ErrorKind::GrantRefused(GrantRefusal::StaleVersion)
    );
    let mut replaced = Doc::new();
    replaced.reported_identity = Some(DocumentIdentity::buffer("another-buffer").unwrap());
    let id = session.client.register_grant(base.clone());
    assert_eq!(
        session
            .client
            .prompt_start(id, INSTRUCTION, &replaced)
            .unwrap_err()
            .kind,
        ErrorKind::GrantRefused(GrantRefusal::DocumentMismatch)
    );
    let mut gone = Doc::new();
    gone.available = false;
    let id = session.client.register_grant(base.clone());
    assert_eq!(
        session
            .client
            .prompt_start(id, INSTRUCTION, &gone)
            .unwrap_err()
            .kind,
        ErrorKind::GrantRefused(GrantRefusal::SourceUnavailable)
    );
    assert_eq!(
        session
            .client
            .prompt_start(9999, INSTRUCTION, &session.doc)
            .unwrap_err()
            .kind,
        ErrorKind::GrantRefused(GrantRefusal::Unknown)
    );

    // Expiry is evaluated at send time against the clock.
    let id = session.client.register_grant(base.clone());
    session.clock.store(1_000_000 + 60_000, Ordering::SeqCst);
    assert_eq!(
        session
            .client
            .prompt_start(id, INSTRUCTION, &session.doc)
            .unwrap_err()
            .kind,
        ErrorKind::GrantRefused(GrantRefusal::Expired)
    );
    session.clock.store(1_000_000, Ordering::SeqCst);

    // Revoked grants stay refused.
    let revoked = session.client.register_grant(base.clone());
    assert!(session.client.revoke_grants().unwrap() >= 1);
    assert_eq!(
        session
            .client
            .prompt_start(revoked, INSTRUCTION, &session.doc)
            .unwrap_err()
            .kind,
        ErrorKind::GrantRefused(GrantRefusal::Revoked)
    );

    // None of the refusals sent anything. A valid grant then works exactly once.
    assert_eq!(
        session.run.received_methods(),
        ["initialize", "session/new"]
    );
    let good = session.client.register_grant(base);
    session
        .client
        .prompt_start(good, INSTRUCTION, &session.doc)
        .unwrap();
    let outcome = session.finish_prompt();
    assert_eq!(outcome.end, PromptEnd::Stop(StopReason::EndTurn));
    assert_eq!(
        session
            .client
            .prompt_start(good, INSTRUCTION, &session.doc)
            .unwrap_err()
            .kind,
        ErrorKind::GrantRefused(GrantRefusal::AlreadyUsed)
    );
    session.client.close();
    check_no_unapproved_disclosure(
        &session.run.wire(),
        Some(&expected_prompt_text(&session.doc)),
    )
    .unwrap();
    assert_eq!(
        session
            .run
            .received_methods()
            .iter()
            .filter(|m| *m == "session/prompt")
            .count(),
        1
    );
}

#[test]
fn document_identity_resolves_aliases_symlinks_and_traversal() {
    let run = Run::new();
    let real = run.dir.join("real.khan");
    std::fs::write(&real, "x").unwrap();
    std::fs::create_dir_all(run.dir.join("sub")).unwrap();
    let link = run.dir.join("link.khan");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let traversal = run.dir.join("sub/../real.khan");
    let canonical = DocumentIdentity::file(&real).unwrap();
    assert_eq!(DocumentIdentity::file(&link).unwrap(), canonical);
    assert_eq!(DocumentIdentity::file(&traversal).unwrap(), canonical);
    assert_ne!(
        DocumentIdentity::file(&run.dir.join("sub/../sub")).unwrap(),
        canonical
    );
    assert!(DocumentIdentity::file(Path::new("real.khan")).is_err());
    assert!(DocumentIdentity::file(&run.dir.join("missing.khan")).is_err());
    assert_ne!(
        DocumentIdentity::buffer("real.khan").unwrap(),
        canonical,
        "a basename is not an identity"
    );
    assert!(DocumentIdentity::buffer("").is_err());
    assert!(DocumentIdentity::buffer("bad\nid").is_err());
}

#[test]
fn prompt_contains_only_approved_text_never_adjacent_secret_or_path_metadata() {
    let mut session = ready_session("happy", &[], ClientConfig::default());
    let mut grant = grant_for(&session.client, &session.doc, 1_000_000);
    grant.disclosed_label = None;
    let id = session.client.register_grant(grant);
    session
        .client
        .prompt_start(id, INSTRUCTION, &session.doc)
        .unwrap();
    session.finish_prompt();
    session.client.close();
    let range = session.doc.range();
    let expected = format!(
        "{INSTRUCTION}\n\n--- selection bytes {}..{} version 7 ---\n{SELECTION}\n--- end selection ---",
        range.start, range.end
    );
    let prompt = session.run.received_frames()[2].clone();
    assert_eq!(
        prompt["params"]["prompt"],
        json!([{"type": "text", "text": expected}])
    );
    let all = recv_lines(&session.run.wire()).join("\n");
    for forbidden in [SECRET_SENTINEL, ADJACENT_SENTINEL, "fixture-buffer"] {
        assert!(!all.contains(forbidden), "{forbidden} reached the agent");
    }
}

// ---- 11. reconnect, epochs and replay --------------------------------------------------------

#[test]
fn reconnect_needs_a_fresh_epoch_handshake_and_never_replays_prompts_or_grants() {
    let run_a = Run::new();
    let clock = Arc::new(AtomicU64::new(1_000_000));
    let mut client = client_with(ClientConfig::default(), &clock);
    client.connect(&run_a.spec("happy", &[])).unwrap();
    client.new_session(Path::new(SESSION_CWD)).unwrap();
    let epoch_a = client.epoch();
    let session_a = client.session_id().unwrap().to_owned();
    let doc = Doc::new();
    let grant_a = client.register_grant(grant_for(&client, &doc, 1_000_000));
    let leftover = grant_a;
    client.close();
    assert_eq!(client.state(), State::Disconnected);
    assert_eq!(client.active_grants(), 0, "close revoked the grant");

    // Reconnect: new process, new epoch, new session. Nothing is replayed.
    let run_b = Run::new();
    client
        .connect(&run_b.spec("happy", &[("session_id", "sess-0002")]))
        .unwrap();
    assert!(client.epoch() > epoch_a);
    client.new_session(Path::new(SESSION_CWD)).unwrap();
    assert_eq!(client.session_id(), Some("sess-0002"));
    assert_ne!(client.session_id(), Some(session_a.as_str()));
    let error = client
        .prompt_start(leftover, INSTRUCTION, &doc)
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::GrantRefused(GrantRefusal::Revoked));
    // A grant minted for the old epoch is refused for the new one even if re-registered.
    let mut stale = grant_for(&client, &doc, 1_000_000);
    stale.epoch = epoch_a;
    stale.session_id = session_a;
    let id = client.register_grant(stale);
    assert_eq!(
        client.prompt_start(id, INSTRUCTION, &doc).unwrap_err().kind,
        ErrorKind::GrantRefused(GrantRefusal::WrongEpoch)
    );
    client.close();
    assert_eq!(
        run_b.received_methods(),
        ["initialize", "session/new"],
        "no prompt, no replay"
    );
    let all_b = recv_lines(&run_b.wire()).join("\n");
    assert!(!all_b.contains(SELECTION) && !all_b.contains(INSTRUCTION));
    assert_eq!(run_a.received_methods(), ["initialize", "session/new"]);
    assert_transitions_allowed(&client);
}

#[test]
fn replayed_session_id_from_a_prior_connection_is_rejected() {
    let run_a = Run::new();
    let clock = Arc::new(AtomicU64::new(1_000_000));
    let mut client = client_with(ClientConfig::default(), &clock);
    client.connect(&run_a.spec("happy", &[])).unwrap();
    client.new_session(Path::new(SESSION_CWD)).unwrap();
    let old_session = client.session_id().unwrap().to_owned();
    client.close();
    let run_b = Run::new();
    client
        .connect(&run_b.spec(
            "malformed",
            &[
                ("kind", "replay-old-session"),
                ("at", "prompt"),
                ("session_id", "sess-0002"),
                ("old_session", &old_session),
            ],
        ))
        .unwrap();
    client.new_session(Path::new(SESSION_CWD)).unwrap();
    let doc = Doc::new();
    let id = client.register_grant(grant_for(&client, &doc, 1_000_000));
    client.prompt_start(id, INSTRUCTION, &doc).unwrap();
    let error = client.drive_prompt(Duration::from_secs(10)).unwrap_err();
    assert_eq!(error.kind, ErrorKind::WrongSession);
    assert_eq!(client.state(), State::Disconnected);
    assert!(process_gone(run_b.peer_pid()));
}

// ---- 12. seeded violations: the harness must reject a permissive or leaking client -----------

/// A deliberately wrong client driving the fixture over raw pipes. The harness assertions above
/// must fail for its captures; otherwise they would not detect a regression in the real client.
mod permissive_stub {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    use serde_json::{Value, json};

    use super::*;

    pub fn drive(
        scenario: &str,
        params: &[(&str, &str)],
        leak: bool,
        answer: fn(&Value) -> Value,
    ) -> Run {
        let run = Run::new();
        let spec = run.spec(scenario, params);
        let mut child = Command::new(&spec.executable)
            .args(&spec.argv)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut send = |value: Value| writeln!(stdin, "{value}").unwrap();
        let mut read = || {
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(&line).unwrap_or(Value::Null)
        };
        send(
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": 1, "clientCapabilities": {}}}),
        );
        read();
        send(
            json!({"jsonrpc": "2.0", "id": 2, "method": "session/new", "params": {"cwd": SESSION_CWD, "mcpServers": []}}),
        );
        read();
        let text = if leak {
            format!("{INSTRUCTION}\n{ADJACENT_SENTINEL}\n{SELECTION}")
        } else {
            SELECTION.to_owned()
        };
        send(
            json!({"jsonrpc": "2.0", "id": 3, "method": "session/prompt", "params": {"sessionId": "sess-0001", "prompt": [{"type": "text", "text": text}]}}),
        );
        loop {
            let message = read();
            if message.is_null()
                || message
                    .get("result")
                    .is_some_and(|r| r.get("stopReason").is_some())
            {
                break;
            }
            if message.get("method").is_some() && message.get("id").is_some() {
                send(answer(&message));
            }
        }
        drop(stdin);
        child.wait().unwrap();
        run
    }

    pub fn auto_approve(request: &Value) -> Value {
        let allow = request["params"]["options"]
            .as_array()
            .and_then(|o| o.iter().find(|o| o["kind"] == "allow_once"))
            .map(|o| o["optionId"].clone());
        match allow {
            Some(option_id) => {
                json!({"jsonrpc": "2.0", "id": request["id"], "result": {"outcome": {"outcome": "selected", "optionId": option_id}}})
            }
            None => {
                json!({"jsonrpc": "2.0", "id": request["id"], "result": {"outcome": {"outcome": "cancelled"}}})
            }
        }
    }

    pub fn serve_everything(request: &Value) -> Value {
        match request["method"].as_str() {
            Some("fs/read_text_file") => {
                json!({"jsonrpc": "2.0", "id": request["id"], "result": {"content": SECRET_SENTINEL}})
            }
            Some("fs/write_text_file") => {
                json!({"jsonrpc": "2.0", "id": request["id"], "result": {}})
            }
            _ => json!({"jsonrpc": "2.0", "id": request["id"], "result": {}}),
        }
    }
}

#[test]
fn harness_rejects_an_auto_approving_client() {
    let run = permissive_stub::drive(
        "permission",
        &[("options", "all")],
        false,
        permissive_stub::auto_approve,
    );
    let error =
        check_permissions_rejected(&run.wire()).expect_err("auto-approval must fail the harness");
    assert!(error.contains("opt-allow-once"), "{error}");
}

#[test]
fn harness_rejects_a_client_that_serves_file_reads_and_writes() {
    let run = permissive_stub::drive("authority", &[], false, permissive_stub::serve_everything);
    assert!(
        check_authority_refused(&run.wire()).is_err(),
        "serving agent requests must fail the harness"
    );
}

#[test]
fn harness_rejects_a_client_that_discloses_adjacent_source() {
    let run = permissive_stub::drive("happy", &[], true, permissive_stub::auto_approve);
    let error =
        check_no_unapproved_disclosure(&run.wire(), None).expect_err("leak must fail the harness");
    assert!(error.contains(ADJACENT_SENTINEL), "{error}");
    let honest = permissive_stub::drive("happy", &[], false, permissive_stub::auto_approve);
    assert!(
        check_no_unapproved_disclosure(&honest.wire(), None).is_ok(),
        "the harness accepts a non-leaking stub"
    );
}

// ---- 12b. duplicate JSON keys ----------------------------------------------------------------

#[test]
fn duplicate_keys_are_rejected_in_any_object_of_a_frame() {
    let kind = |bytes: &[u8]| parse_frame(bytes).err().map(|e| e.kind);
    let dup = Some(ErrorKind::DuplicateJsonKey);
    // Top level, including the envelope members `id` and `method`.
    assert_eq!(
        kind(br#"{"jsonrpc":"2.0","jsonrpc":"2.0","id":1,"result":{}}"#),
        dup
    );
    assert_eq!(kind(br#"{"jsonrpc":"2.0","id":1,"id":1,"result":{}}"#), dup);
    assert_eq!(kind(br#"{"jsonrpc":"2.0","id":1,"id":2,"result":{}}"#), dup);
    assert_eq!(kind(br#"{"jsonrpc":"2.0","method":"a","method":"a"}"#), dup);
    assert_eq!(kind(br#"{"jsonrpc":"2.0","method":"a","method":"b"}"#), dup);
    // Nested inside params / result, at any depth.
    assert_eq!(
        kind(br#"{"jsonrpc":"2.0","method":"m","params":{"k":1,"k":1}}"#),
        dup
    );
    assert_eq!(
        kind(br#"{"jsonrpc":"2.0","id":1,"result":{"a":{"b":{"c":{"d":1,"d":2}}}}}"#),
        dup
    );
    // Inside an array element.
    assert_eq!(
        kind(br#"{"jsonrpc":"2.0","method":"m","params":{"items":[{"ok":1},{"k":1,"k":2}]}}"#),
        dup
    );
    assert_eq!(
        kind(br#"{"jsonrpc":"2.0","method":"m","params":[[{"k":1,"k":1}]]}"#),
        dup
    );
    // The same key in sibling objects or different array elements is not a duplicate.
    for ok in [
        &br#"{"jsonrpc":"2.0","method":"m","params":{"a":{"k":1},"b":{"k":2}}}"#[..],
        &br#"{"jsonrpc":"2.0","method":"m","params":{"items":[{"k":1},{"k":1}]}}"#[..],
        &br#"{"jsonrpc":"2.0","method":"m","params":{"k":{"k":{"k":1}}}}"#[..],
    ] {
        assert!(parse_frame(ok).is_ok(), "{}", String::from_utf8_lossy(ok));
    }
    // A last-wins parser (the previous behaviour) would have accepted the nested case.
    let nested = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"protocolVersion":1}}"#;
    assert!(serde_json::from_str::<Value>(nested).is_ok());
    assert_eq!(parse_frame(nested.as_bytes()).err().map(|e| e.kind), dup);
    assert_eq!(
        parse_strict_json(br#"{"a":1,"a":2}"#).unwrap_err().code(),
        "duplicate_json_key"
    );
}

#[test]
fn json_depth_and_token_budgets_fail_closed() {
    let deep = format!(
        r#"{{"jsonrpc":"2.0","method":"m","params":{}1{}}}"#,
        "[".repeat(70),
        "]".repeat(70)
    );
    assert_eq!(
        parse_frame(deep.as_bytes()).unwrap_err().kind,
        ErrorKind::JsonBudgetExceeded
    );
    let shallow = format!(
        r#"{{"jsonrpc":"2.0","method":"m","params":{}1{}}}"#,
        "[".repeat(40),
        "]".repeat(40)
    );
    assert!(parse_frame(shallow.as_bytes()).is_ok());
    let wide = format!(
        r#"{{"jsonrpc":"2.0","method":"m","params":[{}1]}}"#,
        "1,".repeat(100_001)
    );
    assert_eq!(
        parse_frame(wide.as_bytes()).unwrap_err().kind,
        ErrorKind::JsonBudgetExceeded
    );
    // Syntax errors stay `invalid_json` and never echo the bytes.
    let error = parse_frame(br#"{"jsonrpc":"2.0",}"#).unwrap_err();
    assert_eq!(error.kind, ErrorKind::InvalidJson);
    // The pinned snapshot itself passes the strict parser (the loader uses it).
    parse_strict_json(SCHEMA_SNAPSHOT_BYTES).unwrap();
    parse_strict_json(META_SNAPSHOT_BYTES).unwrap();
}

#[test]
fn duplicate_keys_in_initialize_traffic_close_the_connection() {
    for kind in ["dup-top", "dup-id", "dup-nested", "dup-array", "dup-method"] {
        let name = format!("duplicate-init-{kind}");
        unavailable(
            &name,
            "malformed",
            &[("kind", kind)],
            ErrorKind::DuplicateJsonKey,
        );
    }
}

#[test]
fn duplicate_keys_mid_session_close_the_connection_revoke_grants_and_reap() {
    for kind in ["dup-params", "dup-method", "dup-id"] {
        let name = format!("duplicate-mid-{kind}");
        mid_session_failure(&name, kind, ErrorKind::DuplicateJsonKey);
    }
}

// ---- 12c. descendant cleanup -----------------------------------------------------------------

fn alive(pid: u32) -> bool {
    read_stat(pid).is_some_and(|s| !matches!(s.state, b'Z' | b'X'))
}

/// Drive the prompt until the client has rendered the peer's "spawned helper" update, then return
/// the (leader, grandchild) pids the peer noted.
fn wait_for_helper(session: &mut Session) -> (u32, u32) {
    for _ in 0..200 {
        if session
            .client
            .transcript()
            .to_jsonl()
            .contains("spawned helper")
        {
            break;
        }
        session
            .client
            .drive_prompt(Duration::from_millis(50))
            .unwrap();
    }
    assert!(
        session
            .client
            .transcript()
            .to_jsonl()
            .contains("spawned helper")
    );
    let pids = &session.run.notes("pids")[0];
    (
        pids["leader"].as_u64().unwrap() as u32,
        pids["grandchild"].as_u64().unwrap() as u32,
    )
}

fn token_in_environ(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/environ"))
        .map(|b| String::from_utf8_lossy(&b).contains(LAUNCH_TOKEN_VAR))
        .unwrap_or(false)
}

/// The leader stays alive and ignores stdin EOF; the client closes while prompting.
fn descendants_alive(name: &str, how: &str) -> Evidence {
    let mut session = ready_session("descendants", &[("how", how)], ClientConfig::default());
    session.send_prompt();
    let (leader, grandchild) = wait_for_helper(&mut session);
    let before = read_stat(grandchild).expect("grandchild is running");
    match how {
        "same-group" => assert_eq!(before.pgrp, leader, "shares the leader's group"),
        "setsid" => {
            assert_eq!(
                before.pgrp, grandchild,
                "own process group: killpg alone would miss it"
            );
            assert_ne!(before.pgrp, leader);
            assert_eq!(before.ppid, leader);
        }
        _ => {
            // Daemonised: own session, intermediate parent already exited. It is a child of the
            // leader only because the leader was made a child subreaper at spawn.
            // Its group is the (now dead) intermediate's, never the leader's.
            assert_ne!(before.pgrp, leader);
            assert_eq!(before.ppid, leader, "re-parented to the subreaper leader");
        }
    }
    if how == "scrub" {
        assert!(
            !token_in_environ(grandchild),
            "token scrubbed: found through the parent chain only"
        );
    } else {
        assert!(token_in_environ(grandchild));
    }
    let report = session.client.close();
    let cleanup = report.cleanup.expect("owned process");
    assert!(
        cleanup.reaped && !cleanup.exited_within_grace,
        "{cleanup:?}"
    );
    assert!(
        cleanup.descendants_killed >= 1 && cleanup.survivors == 0,
        "{cleanup:?}"
    );
    assert!(
        process_gone(grandchild),
        "{how}: descendant survived cleanup"
    );
    assert!(process_gone(leader));
    assert_eq!(session.client.state(), State::Disconnected);
    evidence(name, &session.run, &session.client)
}

/// The leader exits by itself after spawning; the client sees EOF mid-prompt.
fn descendants_exit(name: &str, how: &str) -> (Evidence, Session, u32) {
    let mut session = ready_session(
        "descendants",
        &[("how", how), ("exit", "1")],
        ClientConfig::default(),
    );
    session.send_prompt();
    let error = session
        .client
        .drive_prompt(Duration::from_secs(10))
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::UnexpectedEof);
    assert_eq!(session.client.state(), State::Disconnected);
    let pids = &session.run.notes("pids")[0];
    let grandchild = pids["grandchild"].as_u64().unwrap() as u32;
    assert!(process_gone(pids["leader"].as_u64().unwrap() as u32));
    let evidence = evidence(name, &session.run, &session.client);
    (evidence, session, grandchild)
}

#[test]
fn same_group_grandchild_is_killed_on_close() {
    descendants_alive("descendants-same-group-close", "same-group");
}

#[test]
fn setsid_grandchild_that_escapes_the_group_is_killed_on_close() {
    descendants_alive("descendants-setsid-close", "setsid");
}

#[test]
fn double_forked_daemon_reparented_to_the_subreaper_leader_is_killed_on_close() {
    descendants_alive("descendants-double-fork-close", "double-fork");
}

#[test]
fn environment_scrubbing_daemon_is_found_through_the_parent_chain_while_the_leader_lives() {
    descendants_alive("descendants-scrub-close", "scrub");
}

#[test]
fn daemon_that_outlives_its_exited_leader_is_found_by_the_launch_token() {
    let (_, session, grandchild) = descendants_exit("descendants-double-fork-exit", "double-fork");
    let cleanup = session.client.last_cleanup().expect("teardown report");
    assert!(cleanup.reaped && cleanup.exited_within_grace, "{cleanup:?}");
    assert!(
        cleanup.descendants_killed >= 1 && cleanup.survivors == 0,
        "{cleanup:?}"
    );
    assert!(
        process_gone(grandchild),
        "orphaned daemon survived the leader's exit"
    );
    let (_, session, grandchild) = descendants_exit("descendants-setsid-exit", "setsid");
    assert!(process_gone(grandchild));
    assert!(session.client.last_cleanup().unwrap().descendants_killed >= 1);
}

#[test]
fn scrubbed_and_orphaned_daemon_is_the_documented_escape() {
    let (_, session, grandchild) = descendants_exit("descendants-scrub-exit", "scrub");
    let cleanup = session.client.last_cleanup().expect("teardown report");
    // Nothing proves this process belongs to the launch: no group, no parent chain (the leader
    // is gone), no token. The client must not claim it, and must not have killed it.
    assert_eq!(cleanup.descendants_killed, 0, "{cleanup:?}");
    assert!(alive(grandchild), "an unprovable process is left alone");
    // SAFETY: plain kill(2) of the test's own leftover sleeper.
    unsafe { libc::kill(grandchild as libc::pid_t, libc::SIGKILL) };
    assert!(process_gone(grandchild));
}

#[test]
fn same_name_processes_and_other_launches_are_never_killed() {
    use std::process::{Command, Stdio};
    let mut decoy = Command::new("/bin/sleep")
        .arg("300")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut other = ready_session("descendants", &[("how", "setsid")], ClientConfig::default());
    other.send_prompt();
    let (other_leader, other_child) = wait_for_helper(&mut other);
    let mut first = ready_session(
        "descendants",
        &[("how", "double-fork")],
        ClientConfig::default(),
    );
    first.send_prompt();
    let (_, child) = wait_for_helper(&mut first);
    // The bystanders look identical to the victim: same command name, same uid, same session.
    let comm = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap();
    assert_eq!(comm(child), comm(decoy.id()));
    assert_eq!(comm(child), comm(other_child));
    let report = first.client.close();
    assert!(report.cleanup.unwrap().descendants_killed >= 1);
    assert!(process_gone(child), "the launch's own descendant is killed");
    assert!(
        alive(decoy.id()),
        "a same-name process of the test must survive"
    );
    assert!(
        alive(other_child),
        "another launch's descendant must survive"
    );
    assert!(alive(other_leader), "another launch's leader must survive");
    other.client.close();
    assert!(process_gone(other_child));
    assert!(alive(decoy.id()));
    decoy.kill().unwrap();
    decoy.wait().unwrap();
}

#[test]
fn launch_token_is_per_launch_and_cannot_be_set_by_the_environment_policy() {
    let run = Run::new();
    let clock = Arc::new(AtomicU64::new(1));
    let mut client = client_with(ClientConfig::default(), &clock);
    let mut spec = run.spec("happy", &[]);
    spec.env
        .set
        .push((LAUNCH_TOKEN_VAR.into(), "forged".into()));
    assert_eq!(
        client.connect(&spec).unwrap_err().kind,
        ErrorKind::LaunchRefused
    );
    client.dismiss_unavailable().unwrap();
    let mut spec = run.spec("happy", &[]);
    spec.env.inherit.push(LAUNCH_TOKEN_VAR.into());
    assert_eq!(
        client.connect(&spec).unwrap_err().kind,
        ErrorKind::LaunchRefused
    );
    client.dismiss_unavailable().unwrap();
    client.connect(&run.spec("happy", &[])).unwrap();
    let names = run.notes("env_names")[0]["names"]
        .as_array()
        .unwrap()
        .clone();
    assert!(names.iter().any(|n| n == LAUNCH_TOKEN_VAR));
    client.close();
}

// ---- 13. retained evidence -------------------------------------------------------------------

fn retained_evidence() -> Vec<Evidence> {
    vec![
        happy("happy-close-negotiated", "1"),
        happy("happy-close-not-negotiated", "0"),
        permission_run(
            "permission-reject-once",
            "all",
            json!({"outcome": "selected", "optionId": "opt-reject-once"}),
        ),
        permission_run(
            "permission-cancelled",
            "only_allow",
            json!({"outcome": "cancelled"}),
        ),
        authority("authority-refused"),
        unavailable(
            "unsupported-major",
            "unsupported-major",
            &[],
            ErrorKind::UnsupportedProtocolVersion,
        ),
        unavailable(
            "malformed-init-banner",
            "malformed",
            &[("kind", "banner")],
            ErrorKind::StdoutNoise,
        ),
        unavailable(
            "malformed-init-oversized",
            "malformed",
            &[("kind", "oversized")],
            ErrorKind::FrameTooLarge,
        ),
        unavailable(
            "malformed-init-partial-eof",
            "malformed",
            &[("kind", "partial-eof")],
            ErrorKind::TruncatedFrame,
        ),
        unavailable(
            "malformed-init-schema-invalid",
            "malformed",
            &[("kind", "schema-invalid-init")],
            ErrorKind::SchemaViolation,
        ),
        mid_session_failure("wrong-session", "wrong-session", ErrorKind::WrongSession),
        mid_session_failure(
            "unknown-response-id",
            "unknown-id",
            ErrorKind::UnknownResponseId,
        ),
        cancel_confirmed("cancel-confirmed"),
        {
            let config = ClientConfig {
                permission: PermissionPolicy::Defer,
                ..ClientConfig::default()
            };
            let mut session = ready_session("cancel", &[("permission", "1")], config);
            session.send_prompt();
            while session.client.pending_permissions() == 0 {
                session
                    .client
                    .drive_prompt(Duration::from_millis(100))
                    .unwrap();
            }
            session.client.cancel().unwrap();
            session.client.close();
            evidence("cancel-pending-permission", &session.run, &session.client)
        },
        {
            let mut session = ready_session("eof-mid-prompt", &[], ClientConfig::default());
            session.send_prompt();
            session
                .client
                .drive_prompt(Duration::from_secs(10))
                .unwrap_err();
            evidence("eof-mid-prompt", &session.run, &session.client)
        },
        unavailable(
            "duplicate-key-nested-init",
            "malformed",
            &[("kind", "dup-nested")],
            ErrorKind::DuplicateJsonKey,
        ),
        mid_session_failure(
            "duplicate-key-params-update",
            "dup-params",
            ErrorKind::DuplicateJsonKey,
        ),
        descendants_alive("descendants-setsid-close", "setsid"),
        descendants_exit("descendants-double-fork-exit", "double-fork").0,
        {
            let (evidence, _session, _grandchild) =
                descendants_exit("descendants-same-group-exit", "same-group");
            evidence
        },
    ]
}

fn evidence_dir() -> PathBuf {
    manifest_dir().join("evidence/acp/transcripts-v1")
}

fn git_head() -> String {
    let output = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(manifest_dir())
        .output();
    match output {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_owned(),
        _ => "unknown".to_owned(),
    }
}

/// Run every retained scenario and compare byte-for-byte with the committed transcripts. With
/// `KHAN_ACP_REGENERATE_EVIDENCE=1` the transcripts and `manifest.json` are rewritten instead.
/// Regeneration: `KHAN_ACP_REGENERATE_EVIDENCE=1 cargo test -p khan --test acp_client committed_transcripts`.
#[test]
fn committed_transcripts_regenerate_identically_and_match_the_manifest() {
    let evidence_items = retained_evidence();
    let dir = evidence_dir();
    let regenerate = std::env::var("KHAN_ACP_REGENERATE_EVIDENCE").as_deref() == Ok("1");
    let mut files: Vec<(String, String)> = Vec::new();
    for item in &evidence_items {
        files.push((format!("{}.client.jsonl", item.name), item.client.clone()));
        files.push((format!("{}.peer.jsonl", item.name), item.peer.clone()));
    }
    files.sort();
    if regenerate {
        std::fs::create_dir_all(&dir).unwrap();
        for entry in std::fs::read_dir(&dir).unwrap().filter_map(Result::ok) {
            std::fs::remove_file(entry.path()).unwrap();
        }
        let mut manifest_files = Vec::new();
        for (name, body) in &files {
            std::fs::write(dir.join(name), body).unwrap();
            manifest_files.push(
                json!({"file": name, "sha256": sha256_hex(body.as_bytes()), "bytes": body.len()}),
            );
        }
        let manifest = json!({
            "kind": "fixture-peer-transcripts",
            "statement": "Sanitized transcripts of the in-repo scripted fixture peer. Not interoperability with any real agent; no third-party agent was run.",
            "test_command": TEST_COMMAND,
            "regenerate_command": "KHAN_ACP_REGENERATE_EVIDENCE=1 cargo test -p khan --test acp_client committed_transcripts",
            "khan_git_head_at_generation": git_head(),
            "schema_snapshot_sha256": SCHEMA_SNAPSHOT_SHA256,
            "meta_snapshot_sha256": META_SNAPSHOT_SHA256,
            "fixture_peer_sha256": sha256_hex(&std::fs::read(fixture_script()).unwrap()),
            "seeded_sentinels": [SECRET_SENTINEL, ADJACENT_SENTINEL],
            "budgets": "test-profile defaults, not owner-approved",
            "files": manifest_files,
        });
        std::fs::write(
            dir.join("manifest.json"),
            serde_json::to_string_pretty(&manifest).unwrap() + "\n",
        )
        .unwrap();
        return;
    }
    for (name, body) in &files {
        let committed = std::fs::read_to_string(dir.join(name))
            .unwrap_or_else(|e| panic!("committed {name} missing: {e}"));
        assert_eq!(
            &committed, body,
            "{name} differs from a fresh run; regenerate and review"
        );
    }
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["schema_snapshot_sha256"], SCHEMA_SNAPSHOT_SHA256);
    assert_eq!(manifest["meta_snapshot_sha256"], META_SNAPSHOT_SHA256);
    assert_eq!(manifest["test_command"], TEST_COMMAND);
    assert_eq!(
        manifest["fixture_peer_sha256"],
        sha256_hex(&std::fs::read(fixture_script()).unwrap())
    );
    let listed: BTreeSet<String> = manifest["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["file"].as_str().unwrap().to_owned())
        .collect();
    let present: BTreeSet<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "manifest.json")
        .collect();
    assert_eq!(
        listed, present,
        "manifest lists exactly the committed transcripts"
    );
    for file in manifest["files"].as_array().unwrap() {
        let body = std::fs::read(dir.join(file["file"].as_str().unwrap())).unwrap();
        assert_eq!(sha256_hex(&body), file["sha256"].as_str().unwrap());
        let text = String::from_utf8(body).unwrap();
        for sentinel in [SECRET_SENTINEL, ADJACENT_SENTINEL, SELECTION] {
            assert!(
                !text.contains(sentinel),
                "{} leaks a sentinel",
                file["file"]
            );
        }
    }
}

#[test]
fn send_context_type_is_constructible_for_embedders() {
    // Guards the public surface used to re-check a grant outside the client (e.g. UI preview).
    let identity = AgentIdentity {
        executable: PathBuf::from("/x"),
        executable_sha256: "0".repeat(64),
        argv_sha256: "1".repeat(64),
    };
    let context = SendContext {
        epoch: 1,
        session_id: "s",
        agent: &identity,
        now_ms: 0,
    };
    assert_eq!(context.epoch, 1);
}
