//! Text/suggestions-only ACP client state machine.
//!
//! Profile: `clientCapabilities: {}`, `mcpServers: []`, one session, one outstanding prompt,
//! prompt text built only from a re-checked [`DisclosureGrant`], no client filesystem, terminal,
//! elicitation, authentication, `session/load` or `session/resume`. Agent-reported activity is
//! inert data. Any protocol failure closes the connection, revokes every grant and reaps the
//! launched child.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::error::{AcpError, AcpResult, ErrorKind};
use super::grant::{
    Clock, DisclosureGrant, GrantBook, GrantId, LiveDocument, SendContext, SystemClock,
    build_prompt_text,
};
use super::process::{AgentIdentity, CleanupReport, LaunchSpec, launch};
use super::render::{RenderedUpdate, escape_display, render_update};
use super::schema::{Direction, Handler, Schema};
use super::transcript::{Dir, Transcript};
use super::transport::{Budgets, Connection, Envelope, Frame, InboundEvent, ResponseOutcome};

/// The only protocol major this client speaks.
pub const SUPPORTED_PROTOCOL_VERSION: u64 = 1;

/// JSON-RPC "Method not found": the answer to every unadvertised client service.
pub const ERROR_METHOD_NOT_FOUND: i64 = -32601;
/// JSON-RPC "Invalid params".
pub const ERROR_INVALID_PARAMS: i64 = -32602;
/// ACP `auth_required`.
pub const ERROR_AUTH_REQUIRED: i64 = -32000;

static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Disconnected,
    Initializing,
    Unavailable,
    Authentication,
    Ready,
    Session,
    Prompting,
    Cancelling,
    Closing,
}

/// Edges of the proposal's lifecycle diagram, plus the documented extensions
/// `Ready -> Authentication` (agent answers `session/new` with `auth_required`) and
/// `Ready -> Closing` (disconnect or failure before a session exists).
pub const ALLOWED_TRANSITIONS: &[(State, State)] = &[
    (State::Disconnected, State::Initializing),
    (State::Initializing, State::Unavailable),
    (State::Initializing, State::Authentication),
    (State::Initializing, State::Ready),
    (State::Authentication, State::Ready),
    (State::Authentication, State::Unavailable),
    (State::Ready, State::Session),
    (State::Session, State::Prompting),
    (State::Prompting, State::Session),
    (State::Prompting, State::Cancelling),
    (State::Cancelling, State::Session),
    (State::Cancelling, State::Closing),
    (State::Session, State::Closing),
    (State::Prompting, State::Closing),
    (State::Closing, State::Disconnected),
    (State::Unavailable, State::Disconnected),
    // Documented extensions.
    (State::Ready, State::Authentication),
    (State::Ready, State::Closing),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateTransition {
    pub from: State,
    pub to: State,
    pub epoch: u64,
}

/// How `session/request_permission` is answered. No variant can approve anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PermissionPolicy {
    /// Select an offered `reject_once` (else `reject_always`) option; if none is offered answer
    /// `outcome: cancelled`.
    #[default]
    RejectWhenOffered,
    /// Queue the request for the caller. This profile has no approval path, so a queued request
    /// is answered `cancelled` when the turn is cancelled, the session closes or the connection
    /// fails.
    Defer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientConfig {
    pub budgets: Budgets,
    pub permission: PermissionPolicy,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            budgets: Budgets::TEST_PROFILE,
            permission: PermissionPolicy::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthorityKind {
    FileRead,
    FileWrite,
    Terminal,
    Elicitation,
}

/// Audit record. Strings that came from the agent are escaped and bounded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientEvent {
    /// An agent-to-client service request that this profile refuses.
    DeniedAuthority {
        method: String,
        authority: AuthorityKind,
        error_code: i64,
    },
    InvalidParams {
        method: String,
        error_code: i64,
    },
    UnknownMethod {
        method: String,
        error_code: i64,
    },
    PermissionRejected {
        option_id: String,
        kind: String,
    },
    PermissionCancelled {
        reason: &'static str,
    },
    PermissionDeferred,
    /// An agent claimed an edit, delete, move or diff. Requires review; never applied.
    UnexpectedAgentEdit {
        tool_call_id: String,
    },
    IgnoredNotification {
        method: String,
    },
    StaleEpochFrame {
        frame_epoch: u64,
    },
    GrantsRevoked {
        count: usize,
        reason: &'static str,
    },
    EventsDropped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthMethodSummary {
    pub kind: String,
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Negotiated {
    pub protocol_version: u64,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    /// `agentCapabilities.sessionCapabilities.close` was present: `session/close` may be sent.
    pub session_close: bool,
    /// Advertised only; this profile never calls `session/load`.
    pub load_session: bool,
    pub auth_methods: Vec<AuthMethodSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    MaxTurnRequests,
    Refusal,
    Cancelled,
}

impl StopReason {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "end_turn" => Self::EndTurn,
            "max_tokens" => Self::MaxTokens,
            "max_turn_requests" => Self::MaxTurnRequests,
            "refusal" => Self::Refusal,
            "cancelled" => Self::Cancelled,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptEnd {
    /// v1 completion: the response to the outstanding `session/prompt`.
    Stop(StopReason),
    /// The agent answered the prompt with a JSON-RPC error.
    AgentError { code: i64, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptOutcome {
    pub end: PromptEnd,
    pub updates: Vec<RenderedUpdate>,
    pub unexpected_edit_reports: usize,
    pub cancel_requested: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseReport {
    pub grants_revoked: usize,
    pub interrupted_prompt: bool,
    pub session_close_sent: bool,
    pub session_close_acknowledged: bool,
    pub cleanup: Option<CleanupReport>,
    pub stderr_bytes: usize,
    pub stderr_dropped: u64,
}

struct ActivePrompt {
    request_id: u64,
    updates: Vec<RenderedUpdate>,
    edit_reports: usize,
    cancel_requested: bool,
    cancel_deadline: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingMethod {
    Initialize,
    SessionNew,
    SessionPrompt,
    SessionClose,
}

impl PendingMethod {
    fn name(self) -> &'static str {
        match self {
            Self::Initialize => "initialize",
            Self::SessionNew => "session/new",
            Self::SessionPrompt => "session/prompt",
            Self::SessionClose => "session/close",
        }
    }
}

struct Resolved {
    method: PendingMethod,
    request_id: u64,
    outcome: ResponseOutcome,
}

enum Pumped {
    Idle,
    Handled,
    Resolved(Resolved),
}

pub struct AcpClient {
    schema: &'static Schema,
    config: ClientConfig,
    clock: Box<dyn Clock>,
    state: State,
    transitions: Vec<StateTransition>,
    epoch: u64,
    conn: Option<Connection>,
    identity: Option<AgentIdentity>,
    next_request_id: u64,
    pending: HashMap<u64, PendingMethod>,
    answered: HashSet<u64>,
    agent_request_ids: HashSet<String>,
    negotiated: Option<Negotiated>,
    session_id: Option<String>,
    prompt: Option<ActivePrompt>,
    idle_updates: Vec<RenderedUpdate>,
    rendered_total: usize,
    grants: GrantBook,
    deferred: Vec<Value>,
    events: Vec<ClientEvent>,
    transcript: Transcript,
    last_failure: Option<AcpError>,
    last_cleanup: Option<CleanupReport>,
    review_required: bool,
    stderr: (usize, u64),
}

impl AcpClient {
    pub fn new(config: ClientConfig) -> AcpResult<Self> {
        Self::with_clock(config, Box::new(SystemClock))
    }

    pub fn with_clock(config: ClientConfig, clock: Box<dyn Clock>) -> AcpResult<Self> {
        Ok(Self {
            schema: Schema::shared()?,
            config,
            clock,
            state: State::Disconnected,
            transitions: Vec::new(),
            epoch: 0,
            conn: None,
            identity: None,
            next_request_id: 0,
            pending: HashMap::new(),
            answered: HashSet::new(),
            agent_request_ids: HashSet::new(),
            negotiated: None,
            session_id: None,
            prompt: None,
            idle_updates: Vec::new(),
            rendered_total: 0,
            grants: GrantBook::default(),
            deferred: Vec::new(),
            events: Vec::new(),
            transcript: Transcript::default(),
            last_failure: None,
            last_cleanup: None,
            review_required: false,
            stderr: (0, 0),
        })
    }

    // ---- accessors -------------------------------------------------------------------------

    pub fn state(&self) -> State {
        self.state
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    pub fn agent_identity(&self) -> Option<&AgentIdentity> {
        self.identity.as_ref()
    }

    pub fn negotiated(&self) -> Option<&Negotiated> {
        self.negotiated.as_ref()
    }

    pub fn events(&self) -> &[ClientEvent] {
        &self.events
    }

    pub fn transitions(&self) -> &[StateTransition] {
        &self.transitions
    }

    pub fn transcript(&self) -> &Transcript {
        &self.transcript
    }

    pub fn last_failure(&self) -> Option<&AcpError> {
        self.last_failure.as_ref()
    }

    /// Updates that arrived while no prompt was outstanding.
    pub fn idle_updates(&self) -> &[RenderedUpdate] {
        &self.idle_updates
    }

    pub fn active_grants(&self) -> usize {
        self.grants.active_count()
    }

    /// Permission requests queued under [`PermissionPolicy::Defer`].
    pub fn pending_permissions(&self) -> usize {
        self.deferred.len()
    }

    pub fn requires_review(&self) -> bool {
        self.review_required
    }

    /// The user reviewed the reported agent edit; prompts are allowed again.
    pub fn acknowledge_review(&mut self) {
        self.review_required = false;
    }

    // ---- state helpers ---------------------------------------------------------------------

    fn transition(&mut self, to: State) {
        // Every call site follows ALLOWED_TRANSITIONS; the table is asserted by tests.
        self.transitions.push(StateTransition {
            from: self.state,
            to,
            epoch: self.epoch,
        });
        self.state = to;
    }

    fn require(&self, allowed: &[State], what: &str) -> AcpResult<()> {
        if allowed.contains(&self.state) {
            Ok(())
        } else {
            Err(AcpError::new(
                ErrorKind::InvalidState,
                format!("{what} is not allowed in state {:?}", self.state),
            ))
        }
    }

    fn event(&mut self, event: ClientEvent) {
        if self.events.len() >= self.config.budgets.max_events {
            if self.events.last() != Some(&ClientEvent::EventsDropped) {
                self.events.pop();
                self.events.push(ClientEvent::EventsDropped);
            }
            return;
        }
        self.events.push(event);
    }

    fn connection(&self) -> AcpResult<&Connection> {
        self.conn
            .as_ref()
            .ok_or_else(|| AcpError::new(ErrorKind::InvalidState, "no connection"))
    }

    // ---- outbound --------------------------------------------------------------------------

    fn def_name(
        &self,
        handler: Handler,
        method: &str,
        pick: fn(&super::schema::MethodDefs) -> &Option<String>,
    ) -> AcpResult<String> {
        self.schema
            .method_defs(handler, method)
            .and_then(|defs| pick(defs).clone())
            .ok_or_else(|| {
                AcpError::new(
                    ErrorKind::SchemaDefinitionUnknown,
                    format!("snapshot has no definition for {method}"),
                )
            })
    }

    /// Validate against the `Client` root and the member definition, record, send.
    fn emit(&mut self, message: Value, def: &str, member: &str) -> AcpResult<()> {
        self.schema
            .validate_message(Direction::ClientToAgent, &message)?;
        self.schema
            .validate_def(def, message.get(member).unwrap_or(&Value::Null))?;
        let sent = self.connection()?.send(&message);
        match sent {
            Ok(_) => {
                self.transcript.record_frame(Dir::ClientToAgent, &message);
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn send_request(
        &mut self,
        method: &'static str,
        params: Value,
        pending: PendingMethod,
    ) -> AcpResult<u64> {
        let def = self.def_name(Handler::Agent, method, |d| &d.request)?;
        self.next_request_id += 1;
        let id = self.next_request_id;
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.emit(message, &def, "params")?;
        self.pending.insert(id, pending);
        Ok(id)
    }

    fn send_notification(&mut self, method: &'static str, params: Value) -> AcpResult<()> {
        let def = self.def_name(Handler::Agent, method, |d| &d.notification)?;
        self.emit(
            json!({"jsonrpc": "2.0", "method": method, "params": params}),
            &def,
            "params",
        )
    }

    fn send_result(&mut self, id: &Value, method: &str, result: Value) -> AcpResult<()> {
        let def = self.def_name(Handler::Client, method, |d| &d.response)?;
        self.emit(
            json!({"jsonrpc": "2.0", "id": id, "result": result}),
            &def,
            "result",
        )
    }

    fn send_error(&mut self, id: &Value, code: i64, message: &str, reason: &str) -> AcpResult<()> {
        let error = json!({"code": code, "message": message, "data": {"reason": reason}});
        self.emit(
            json!({"jsonrpc": "2.0", "id": id, "error": error}),
            "Error",
            "error",
        )
    }

    fn cancelled_outcome() -> Value {
        json!({"outcome": {"outcome": "cancelled"}})
    }

    /// Answer every queued permission request with `cancelled`. Best effort on send errors: the
    /// request stays unanswered only if the transport is already dead.
    fn cancel_deferred(&mut self, reason: &'static str) {
        for id in std::mem::take(&mut self.deferred) {
            if self
                .send_result(&id, "session/request_permission", Self::cancelled_outcome())
                .is_ok()
            {
                self.event(ClientEvent::PermissionCancelled { reason });
            }
        }
    }

    // ---- inbound ---------------------------------------------------------------------------

    fn clip(&self, text: &str) -> String {
        escape_display(text, 64)
    }

    fn pump_once(&mut self, wait: Duration) -> AcpResult<Pumped> {
        let Some(inbound) = self.connection()?.recv(wait)? else {
            return Ok(Pumped::Idle);
        };
        if inbound.epoch != self.epoch {
            self.event(ClientEvent::StaleEpochFrame {
                frame_epoch: inbound.epoch,
            });
            return Ok(Pumped::Handled);
        }
        match inbound.event {
            InboundEvent::Eof => Err(AcpError::new(
                ErrorKind::UnexpectedEof,
                "agent closed stdout",
            )),
            InboundEvent::Failed(error) => {
                self.transcript
                    .record_failure(Dir::AgentToClient, error.code());
                Err(error)
            }
            InboundEvent::Frame(frame) => self.handle_frame(frame),
        }
    }

    fn handle_frame(&mut self, frame: Frame) -> AcpResult<Pumped> {
        self.transcript
            .record_frame(Dir::AgentToClient, &frame.value);
        self.schema
            .validate_message(Direction::AgentToClient, &frame.value)?;
        match frame.envelope {
            Envelope::Request { id, method, params } => {
                self.handle_request(id, &method, params)?;
                Ok(Pumped::Handled)
            }
            Envelope::Notification { method, params } => {
                self.handle_notification(&method, params)?;
                Ok(Pumped::Handled)
            }
            Envelope::Response { id, outcome } => {
                self.handle_response(&id, outcome).map(Pumped::Resolved)
            }
        }
    }

    fn handle_response(&mut self, id: &Value, outcome: ResponseOutcome) -> AcpResult<Resolved> {
        let Some(request_id) = id.as_u64() else {
            return Err(AcpError::new(
                ErrorKind::UnknownResponseId,
                "response id is not one this client issued",
            ));
        };
        let Some(method) = self.pending.remove(&request_id) else {
            let kind = if self.answered.contains(&request_id) {
                ErrorKind::DuplicateResponseId
            } else {
                ErrorKind::UnknownResponseId
            };
            return Err(AcpError::new(
                kind,
                format!("response id {request_id} has no outstanding request"),
            ));
        };
        self.answered.insert(request_id);
        match &outcome {
            ResponseOutcome::Result(result) => {
                let def = self.def_name(Handler::Agent, method.name(), |d| &d.response)?;
                self.schema.validate_def(&def, result)?;
            }
            ResponseOutcome::Error(error) => self.schema.validate_def("Error", error)?,
        }
        Ok(Resolved {
            method,
            request_id,
            outcome,
        })
    }

    fn handle_request(&mut self, id: Value, method: &str, params: Option<Value>) -> AcpResult<()> {
        if self.agent_request_ids.len() >= self.config.budgets.max_agent_requests {
            return Err(AcpError::new(
                ErrorKind::OutputExhausted,
                "agent request budget exhausted",
            ));
        }
        if !self.agent_request_ids.insert(id.to_string()) {
            return Err(AcpError::new(
                ErrorKind::DuplicateRequestId,
                "agent reused a request id",
            ));
        }
        let authority = match method {
            "fs/read_text_file" => Some(AuthorityKind::FileRead),
            "fs/write_text_file" => Some(AuthorityKind::FileWrite),
            "terminal/create"
            | "terminal/output"
            | "terminal/release"
            | "terminal/wait_for_exit"
            | "terminal/kill" => Some(AuthorityKind::Terminal),
            "elicitation/create" => Some(AuthorityKind::Elicitation),
            _ => None,
        };
        let is_permission = method == "session/request_permission";
        let known = authority.is_some() || is_permission;
        let request_def = if known {
            self.schema
                .method_defs(Handler::Client, method)
                .and_then(|d| d.request.clone())
        } else {
            None
        };
        let Some(request_def) = request_def else {
            let shown = self.clip(method);
            self.send_error(
                &id,
                ERROR_METHOD_NOT_FOUND,
                "Method not found",
                "unknown_method",
            )?;
            self.event(ClientEvent::UnknownMethod {
                method: shown,
                error_code: ERROR_METHOD_NOT_FOUND,
            });
            return Ok(());
        };
        if self
            .schema
            .validate_def(&request_def, params.as_ref().unwrap_or(&Value::Null))
            .is_err()
        {
            self.send_error(
                &id,
                ERROR_INVALID_PARAMS,
                "Invalid params",
                "invalid_params",
            )?;
            self.event(ClientEvent::InvalidParams {
                method: method.to_owned(),
                error_code: ERROR_INVALID_PARAMS,
            });
            return Ok(());
        }
        if let Some(authority) = authority {
            self.send_error(
                &id,
                ERROR_METHOD_NOT_FOUND,
                "Method not found",
                "denied_authority",
            )?;
            self.event(ClientEvent::DeniedAuthority {
                method: method.to_owned(),
                authority,
                error_code: ERROR_METHOD_NOT_FOUND,
            });
            return Ok(());
        }
        self.handle_permission(&id, params.unwrap_or(Value::Null))
    }

    fn handle_permission(&mut self, id: &Value, params: Value) -> AcpResult<()> {
        let session = params.get("sessionId").and_then(Value::as_str);
        if session.is_none() || session != self.session_id.as_deref() {
            return Err(AcpError::new(
                ErrorKind::WrongSession,
                "permission request names another session",
            ));
        }
        if self.state == State::Cancelling {
            self.send_result(id, "session/request_permission", Self::cancelled_outcome())?;
            self.event(ClientEvent::PermissionCancelled {
                reason: "turn_cancelling",
            });
            return Ok(());
        }
        if self.config.permission == PermissionPolicy::Defer {
            self.deferred.push(id.clone());
            self.event(ClientEvent::PermissionDeferred);
            return Ok(());
        }
        let options = params.get("options").and_then(Value::as_array);
        let pick = |wanted: &str| {
            options
                .into_iter()
                .flatten()
                .find(|o| o.get("kind").and_then(Value::as_str) == Some(wanted))
        };
        match pick("reject_once").or_else(|| pick("reject_always")) {
            Some(option) => {
                let option_id = option
                    .get("optionId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let kind = option
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                self.send_result(
                    id,
                    "session/request_permission",
                    json!({"outcome": {"outcome": "selected", "optionId": option_id}}),
                )?;
                let option_id = self.clip(&option_id);
                self.event(ClientEvent::PermissionRejected { option_id, kind });
            }
            None => {
                self.send_result(id, "session/request_permission", Self::cancelled_outcome())?;
                self.event(ClientEvent::PermissionCancelled {
                    reason: "no_reject_option_offered",
                });
            }
        }
        Ok(())
    }

    fn handle_notification(&mut self, method: &str, params: Option<Value>) -> AcpResult<()> {
        let params = params.unwrap_or(Value::Null);
        match method {
            "session/update" => self.handle_update(&params),
            "elicitation/complete" | "$/cancel_request" => {
                let def = self
                    .schema
                    .method_defs(
                        if method == "$/cancel_request" {
                            Handler::Protocol
                        } else {
                            Handler::Client
                        },
                        method,
                    )
                    .and_then(|d| d.notification.clone())
                    .ok_or_else(|| {
                        AcpError::new(ErrorKind::SchemaDefinitionUnknown, method.to_owned())
                    })?;
                self.schema.validate_def(&def, &params)?;
                if method == "$/cancel_request" {
                    self.cancel_deferred_request(params.get("requestId"));
                }
                self.event(ClientEvent::IgnoredNotification {
                    method: method.to_owned(),
                });
                Ok(())
            }
            other => {
                let shown = self.clip(other);
                self.event(ClientEvent::IgnoredNotification { method: shown });
                Ok(())
            }
        }
    }

    fn cancel_deferred_request(&mut self, request_id: Option<&Value>) {
        let Some(request_id) = request_id else { return };
        if let Some(position) = self.deferred.iter().position(|id| id == request_id) {
            let id = self.deferred.remove(position);
            if self
                .send_result(&id, "session/request_permission", Self::cancelled_outcome())
                .is_ok()
            {
                self.event(ClientEvent::PermissionCancelled {
                    reason: "agent_cancel_request",
                });
            }
        }
    }

    fn handle_update(&mut self, params: &Value) -> AcpResult<()> {
        self.schema.validate_def("SessionNotification", params)?;
        let session = params.get("sessionId").and_then(Value::as_str);
        if session.is_none() || session != self.session_id.as_deref() {
            return Err(AcpError::new(
                ErrorKind::WrongSession,
                "session/update names another session",
            ));
        }
        if self.rendered_total >= self.config.budgets.max_rendered_updates {
            return Err(AcpError::new(
                ErrorKind::OutputExhausted,
                "rendered update budget exhausted",
            ));
        }
        self.rendered_total += 1;
        let outside_turn = self.prompt.is_none();
        let after_cancel = self.prompt.as_ref().is_some_and(|p| p.cancel_requested);
        let rendered = render_update(
            params.get("update").unwrap_or(&Value::Null),
            self.config.budgets.max_rendered_text_bytes,
            outside_turn,
            after_cancel,
        );
        if rendered.reports_edit() {
            self.review_required = true;
            let tool_call_id = rendered
                .tool
                .as_ref()
                .map(|t| t.call_id.clone())
                .unwrap_or_default();
            self.event(ClientEvent::UnexpectedAgentEdit { tool_call_id });
        }
        match self.prompt.as_mut() {
            Some(prompt) => {
                if rendered.reports_edit() {
                    prompt.edit_reports += 1;
                }
                prompt.updates.push(rendered);
            }
            None => self.idle_updates.push(rendered),
        }
        Ok(())
    }

    // ---- lifecycle -------------------------------------------------------------------------

    /// Launch `spec` directly and run `initialize`.
    pub fn connect(&mut self, spec: &LaunchSpec) -> AcpResult<Negotiated> {
        self.require(&[State::Disconnected], "connect")?;
        let epoch = NEXT_EPOCH.fetch_add(1, Ordering::SeqCst);
        self.begin(epoch);
        let launched = match launch(spec, self.config.budgets.max_stderr_bytes) {
            Ok(launched) => launched,
            Err(error) => return Err(self.fail(error)),
        };
        let connection = Connection::from_streams(
            epoch,
            Box::new(launched.stdout),
            Box::new(launched.stdin),
            self.config.budgets.clone(),
        )
        .with_process(launched.process, launched.stderr);
        self.identity = Some(launched.identity);
        self.conn = Some(connection);
        self.initialize()
    }

    /// Run `initialize` over caller-supplied streams (no child process is owned).
    pub fn connect_streams(
        &mut self,
        identity: AgentIdentity,
        reader: Box<dyn Read + Send>,
        writer: Box<dyn Write + Send>,
    ) -> AcpResult<Negotiated> {
        self.require(&[State::Disconnected], "connect")?;
        let epoch = NEXT_EPOCH.fetch_add(1, Ordering::SeqCst);
        self.begin(epoch);
        self.identity = Some(identity);
        self.conn = Some(Connection::from_streams(
            epoch,
            reader,
            writer,
            self.config.budgets.clone(),
        ));
        self.initialize()
    }

    fn begin(&mut self, epoch: u64) {
        self.epoch = epoch;
        self.transition(State::Initializing);
        self.next_request_id = 0;
        self.pending.clear();
        self.answered.clear();
        self.agent_request_ids.clear();
        self.negotiated = None;
        self.session_id = None;
        self.prompt = None;
        self.idle_updates.clear();
        self.rendered_total = 0;
        self.deferred.clear();
        self.transcript = Transcript::default();
        self.last_failure = None;
        self.last_cleanup = None;
        self.review_required = false;
        self.stderr = (0, 0);
    }

    fn initialize(&mut self) -> AcpResult<Negotiated> {
        let params =
            json!({"protocolVersion": SUPPORTED_PROTOCOL_VERSION, "clientCapabilities": {}});
        let timeout = self.config.budgets.initialize_timeout;
        let outcome = self
            .send_request("initialize", params, PendingMethod::Initialize)
            .and_then(|id| self.await_response(id, timeout));
        let resolved = match outcome {
            Ok(resolved) => resolved,
            Err(error) => return Err(self.fail(error)),
        };
        let result = match resolved.outcome {
            ResponseOutcome::Result(result) => result,
            ResponseOutcome::Error(error) => {
                return Err(self.fail(agent_error("initialize", &error)));
            }
        };
        let version = result
            .get("protocolVersion")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        if version != SUPPORTED_PROTOCOL_VERSION {
            return Err(self.fail(AcpError::new(
                ErrorKind::UnsupportedProtocolVersion,
                format!("agent negotiated protocol {version}; only {SUPPORTED_PROTOCOL_VERSION} is supported"),
            )));
        }
        let negotiated = self.summarize(&result, version);
        self.negotiated = Some(negotiated.clone());
        self.transition(State::Ready);
        Ok(negotiated)
    }

    fn summarize(&self, result: &Value, version: u64) -> Negotiated {
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(|s| self.clip(s));
        let info = result.get("agentInfo").filter(|v| v.is_object());
        let capabilities = result.get("agentCapabilities");
        let close = capabilities
            .and_then(|c| c.get("sessionCapabilities"))
            .and_then(|s| s.get("close"))
            .is_some_and(Value::is_object);
        let load = capabilities
            .and_then(|c| c.get("loadSession"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let auth_methods = result
            .get("authMethods")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|m| AuthMethodSummary {
                kind: text(m, "type").unwrap_or_else(|| "agent".to_owned()),
                id: text(m, "id").unwrap_or_default(),
                name: text(m, "name").unwrap_or_default(),
            })
            .collect();
        Negotiated {
            protocol_version: version,
            agent_name: info.and_then(|i| text(i, "name")),
            agent_version: info.and_then(|i| text(i, "version")),
            session_close: close,
            load_session: load,
            auth_methods,
        }
    }

    /// Pump until the response to `id` arrives or `timeout` passes.
    fn await_response(&mut self, id: u64, timeout: Duration) -> AcpResult<Resolved> {
        let deadline = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(AcpError::new(
                    ErrorKind::ResponseTimeout,
                    format!("no response to request {id} within {timeout:?}"),
                ));
            }
            if let Pumped::Resolved(resolved) = self.pump_once(deadline - now)? {
                if resolved.request_id == id {
                    return Ok(resolved);
                }
                return Err(AcpError::new(
                    ErrorKind::InvalidState,
                    format!(
                        "response to {} arrived while awaiting request {id}",
                        resolved.method.name()
                    ),
                ));
            }
        }
    }

    /// `session/new` with the caller's absolute `cwd` and an empty MCP list.
    pub fn new_session(&mut self, cwd: &Path) -> AcpResult<String> {
        self.require(&[State::Ready], "session/new")?;
        let cwd_text = cwd
            .to_str()
            .filter(|t| cwd.is_absolute() && !t.contains('\0'));
        let Some(cwd_text) = cwd_text else {
            return Err(AcpError::new(
                ErrorKind::CwdNotAbsolute,
                "session cwd must be an absolute UTF-8 path",
            ));
        };
        let params = json!({"cwd": cwd_text, "mcpServers": []});
        let timeout = self.config.budgets.session_new_timeout;
        let outcome = self
            .send_request("session/new", params, PendingMethod::SessionNew)
            .and_then(|id| self.await_response(id, timeout));
        let resolved = match outcome {
            Ok(resolved) => resolved,
            Err(error) => return Err(self.fail(error)),
        };
        match resolved.outcome {
            ResponseOutcome::Result(result) => {
                let session = result
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if session.is_empty() {
                    return Err(
                        self.fail(AcpError::new(ErrorKind::SchemaViolation, "empty sessionId"))
                    );
                }
                self.session_id = Some(session.to_owned());
                self.transition(State::Session);
                Ok(session.to_owned())
            }
            ResponseOutcome::Error(error) => {
                let code = error.get("code").and_then(Value::as_i64);
                if code == Some(ERROR_AUTH_REQUIRED) {
                    // No agent-driven login is implemented: report unavailable, never log in.
                    self.transition(State::Authentication);
                    let ids: Vec<String> = self
                        .negotiated
                        .iter()
                        .flat_map(|n| {
                            n.auth_methods
                                .iter()
                                .map(|m| format!("{}:{}", m.kind, m.id))
                        })
                        .collect();
                    let failure = AcpError::new(
                        ErrorKind::AuthenticationRequired,
                        format!(
                            "agent requires authentication (advertised methods: {})",
                            ids.join(",")
                        ),
                    );
                    return Err(self.fail(failure));
                }
                Err(agent_error("session/new", &error))
            }
        }
    }

    /// Optional agent capability that this profile does not implement.
    pub fn load_session(&self, _session_id: &str) -> AcpResult<()> {
        Err(AcpError::new(
            ErrorKind::UnsupportedByProfile,
            "session/load is not part of the text-only profile",
        ))
    }

    /// Optional agent capability that this profile does not implement.
    pub fn resume_session(&self, _session_id: &str) -> AcpResult<()> {
        Err(AcpError::new(
            ErrorKind::UnsupportedByProfile,
            "session/resume is not part of the text-only profile",
        ))
    }

    /// Register a caller-built grant. The grant is validated at send time, not here.
    pub fn register_grant(&mut self, grant: DisclosureGrant) -> GrantId {
        self.grants.register(grant)
    }

    /// Revoke every grant. A turn in flight moves to `Cancelling` (grant revoked).
    pub fn revoke_grants(&mut self) -> AcpResult<usize> {
        let count = self.grants.revoke_all();
        if count > 0 {
            self.event(ClientEvent::GrantsRevoked {
                count,
                reason: "user_revoked",
            });
        }
        if self.state == State::Prompting {
            self.begin_cancel()?;
        }
        Ok(count)
    }

    /// Re-check the grant immediately before sending and, if every condition holds, send one
    /// `session/prompt` whose text is built only from the grant plus `instruction`.
    pub fn prompt_start(
        &mut self,
        grant: GrantId,
        instruction: &str,
        live: &dyn LiveDocument,
    ) -> AcpResult<()> {
        self.require(&[State::Session], "session/prompt")?;
        if self.review_required {
            return Err(AcpError::new(
                ErrorKind::ReviewRequired,
                "an agent edit report awaits review (unexpected_agent_edit)",
            ));
        }
        let session = self.session_id.clone().unwrap_or_default();
        let Some(identity) = self.identity.clone() else {
            return Err(AcpError::new(ErrorKind::InvalidState, "no agent identity"));
        };
        let context = SendContext {
            epoch: self.epoch,
            session_id: &session,
            agent: &identity,
            now_ms: self.clock.now_ms(),
        };
        let grant = self.grants.check_and_consume(grant, &context, live)?;
        let text = build_prompt_text(
            &grant,
            instruction,
            self.config.budgets.max_prompt_text_bytes,
        )?;
        let params = json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]});
        let id = match self.send_request("session/prompt", params, PendingMethod::SessionPrompt) {
            Ok(id) => id,
            Err(error) => return Err(self.fail(error)),
        };
        self.prompt = Some(ActivePrompt {
            request_id: id,
            updates: Vec::new(),
            edit_reports: 0,
            cancel_requested: false,
            cancel_deadline: None,
        });
        self.transition(State::Prompting);
        Ok(())
    }

    /// Pump inbound frames for up to `timeout`. `Ok(None)`: still waiting. `Ok(Some(_))`: the
    /// v1 response to the outstanding prompt arrived. A missed cancel deadline closes the
    /// connection with `cancel_timeout`.
    pub fn drive_prompt(&mut self, timeout: Duration) -> AcpResult<Option<PromptOutcome>> {
        self.require(&[State::Prompting, State::Cancelling], "drive_prompt")?;
        let limit = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            let cancel_deadline = self.prompt.as_ref().and_then(|p| p.cancel_deadline);
            if cancel_deadline.is_some_and(|d| now >= d) {
                return Err(self.fail(AcpError::new(
                    ErrorKind::CancelTimeout,
                    "agent did not answer the cancelled prompt before the deadline",
                )));
            }
            if now >= limit {
                return Ok(None);
            }
            let stop = cancel_deadline.map_or(limit, |d| d.min(limit));
            match self.pump_once(stop.saturating_duration_since(now)) {
                Err(error) => return Err(self.fail(error)),
                Ok(Pumped::Idle | Pumped::Handled) => {}
                Ok(Pumped::Resolved(resolved)) => {
                    let is_prompt = self
                        .prompt
                        .as_ref()
                        .is_some_and(|p| p.request_id == resolved.request_id);
                    if resolved.method != PendingMethod::SessionPrompt || !is_prompt {
                        return Err(self.fail(AcpError::new(
                            ErrorKind::InvalidState,
                            "unexpected resolved response",
                        )));
                    }
                    return self.finish_prompt(resolved.outcome).map(Some);
                }
            }
        }
    }

    fn finish_prompt(&mut self, outcome: ResponseOutcome) -> AcpResult<PromptOutcome> {
        let Some(prompt) = self.prompt.take() else {
            return Err(self.fail(AcpError::new(
                ErrorKind::InvalidState,
                "no outstanding prompt",
            )));
        };
        let end = match outcome {
            ResponseOutcome::Result(result) => {
                let reason = result
                    .get("stopReason")
                    .and_then(Value::as_str)
                    .and_then(StopReason::parse);
                match reason {
                    Some(reason) => PromptEnd::Stop(reason),
                    None => {
                        return Err(self.fail(AcpError::new(
                            ErrorKind::SchemaViolation,
                            "unknown stopReason",
                        )));
                    }
                }
            }
            ResponseOutcome::Error(error) => PromptEnd::AgentError {
                code: error.get("code").and_then(Value::as_i64).unwrap_or(0),
                message: self.clip(error.get("message").and_then(Value::as_str).unwrap_or("")),
            },
        };
        self.transition(State::Session);
        Ok(PromptOutcome {
            end,
            updates: prompt.updates,
            unexpected_edit_reports: prompt.edit_reports,
            cancel_requested: prompt.cancel_requested,
        })
    }

    /// Non-blocking interrupt: revoke grants, answer pending permissions `cancelled`, send
    /// `session/cancel`, enter `Cancelling`. Drive the prompt to its response afterwards.
    pub fn begin_cancel(&mut self) -> AcpResult<()> {
        self.require(&[State::Prompting], "cancel")?;
        let count = self.grants.revoke_all();
        if count > 0 {
            self.event(ClientEvent::GrantsRevoked {
                count,
                reason: "cancel",
            });
        }
        self.cancel_deferred("cancel");
        let session = self.session_id.clone().unwrap_or_default();
        if let Err(error) = self.send_notification("session/cancel", json!({"sessionId": session}))
        {
            return Err(self.fail(error));
        }
        let deadline = Instant::now() + self.config.budgets.cancel_deadline;
        if let Some(prompt) = self.prompt.as_mut() {
            prompt.cancel_requested = true;
            prompt.cancel_deadline = Some(deadline);
        }
        self.transition(State::Cancelling);
        Ok(())
    }

    /// Cancel and wait for the prompt response (normally `stopReason: cancelled`) or fail with
    /// `cancel_timeout` after closing the connection.
    pub fn cancel(&mut self) -> AcpResult<PromptOutcome> {
        self.begin_cancel()?;
        let wait = self.config.budgets.cancel_deadline + Duration::from_secs(1);
        match self.drive_prompt(wait)? {
            Some(outcome) => Ok(outcome),
            None => Err(self.fail(AcpError::new(
                ErrorKind::CancelTimeout,
                "cancel wait ended without a response",
            ))),
        }
    }

    /// User closure: revoke grants first, cancel outstanding work, `session/close` only if
    /// negotiated, then close the transport and reap the launched child.
    pub fn close(&mut self) -> CloseReport {
        let mut report = CloseReport {
            grants_revoked: 0,
            interrupted_prompt: false,
            session_close_sent: false,
            session_close_acknowledged: false,
            cleanup: None,
            stderr_bytes: 0,
            stderr_dropped: 0,
        };
        match self.state {
            State::Disconnected => return report,
            State::Unavailable => {
                self.transition(State::Disconnected);
                return report;
            }
            State::Initializing | State::Authentication | State::Closing => return report,
            _ => {}
        }
        self.transition(State::Closing);
        report.grants_revoked = self.grants.revoke_all();
        if report.grants_revoked > 0 {
            self.event(ClientEvent::GrantsRevoked {
                count: report.grants_revoked,
                reason: "close",
            });
        }
        self.cancel_deferred("close");
        let session = self.session_id.clone();
        if let Some(prompt) = &self.prompt {
            report.interrupted_prompt = true;
            if !prompt.cancel_requested
                && let Some(session) = &session
            {
                let _ = self.send_notification("session/cancel", json!({"sessionId": session}));
            }
        }
        let negotiated_close = self.negotiated.as_ref().is_some_and(|n| n.session_close);
        if negotiated_close && let Some(session) = &session {
            let timeout = self.config.budgets.close_timeout;
            let sent = self.send_request(
                "session/close",
                json!({"sessionId": session}),
                PendingMethod::SessionClose,
            );
            if let Ok(id) = sent {
                report.session_close_sent = true;
                report.session_close_acknowledged = self.await_close_response(id, timeout);
            }
        }
        report.cleanup = self.teardown();
        report.stderr_bytes = self.stderr.0;
        report.stderr_dropped = self.stderr.1;
        self.transition(State::Disconnected);
        report
    }

    fn await_close_response(&mut self, id: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            match self.pump_once(deadline - now) {
                Ok(Pumped::Resolved(resolved)) if resolved.request_id == id => {
                    return matches!(resolved.outcome, ResponseOutcome::Result(_));
                }
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    }

    /// Process at most one inbound item while no prompt is outstanding (v1 allows `session/update`
    /// outside a turn). Returns whether an item was processed. Any protocol failure closes the
    /// connection and is returned.
    pub fn poll(&mut self, timeout: Duration) -> AcpResult<bool> {
        self.require(&[State::Ready, State::Session], "poll")?;
        match self.pump_once(timeout) {
            Ok(Pumped::Idle) => Ok(false),
            Ok(Pumped::Handled) => Ok(true),
            Ok(Pumped::Resolved(_)) => Err(self.fail(AcpError::new(
                ErrorKind::InvalidState,
                "response arrived with no request outstanding",
            ))),
            Err(error) => Err(self.fail(error)),
        }
    }

    /// Leave `Unavailable` after the user acknowledged the error.
    pub fn dismiss_unavailable(&mut self) -> AcpResult<()> {
        self.require(&[State::Unavailable], "dismiss_unavailable")?;
        self.transition(State::Disconnected);
        Ok(())
    }

    // ---- failure and teardown --------------------------------------------------------------

    /// Fail closed: revoke every grant, close the transport, reap the child.
    fn fail(&mut self, error: AcpError) -> AcpError {
        self.last_failure = Some(error.clone());
        match self.state {
            State::Initializing | State::Authentication => {
                self.teardown();
                self.transition(State::Unavailable);
            }
            State::Ready | State::Session | State::Prompting | State::Cancelling => {
                self.transition(State::Closing);
                self.teardown();
                self.transition(State::Disconnected);
            }
            State::Disconnected | State::Unavailable | State::Closing => {}
        }
        error
    }

    fn teardown(&mut self) -> Option<CleanupReport> {
        let revoked = self.grants.revoke_all();
        if revoked > 0 {
            self.event(ClientEvent::GrantsRevoked {
                count: revoked,
                reason: "connection_closed",
            });
        }
        self.deferred.clear();
        self.pending.clear();
        self.prompt = None;
        self.session_id = None;
        let mut connection = self.conn.take()?;
        let report = connection.close();
        if let Some((bytes, dropped)) = connection.stderr_snapshot() {
            self.stderr = (bytes.len(), dropped);
        }
        self.last_cleanup = report.clone();
        report
    }

    /// Cleanup report of the most recent teardown that owned a launched child.
    pub fn last_cleanup(&self) -> Option<&CleanupReport> {
        self.last_cleanup.as_ref()
    }

    /// Latest retained stderr of the current/last launched child (bounded, untrusted text).
    pub fn stderr_counts(&self) -> (usize, u64) {
        self.stderr
    }
}

fn agent_error(context: &str, error: &Value) -> AcpError {
    let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
    let message = escape_display(
        error.get("message").and_then(Value::as_str).unwrap_or(""),
        128,
    );
    AcpError::new(
        ErrorKind::AgentError,
        format!("{context} failed with code {code}: {message}"),
    )
}

impl Drop for AcpClient {
    fn drop(&mut self) {
        self.grants.revoke_all();
        if let Some(mut connection) = self.conn.take() {
            connection.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::transport::{Inbound, parse_frame};
    use std::io::Cursor;

    #[test]
    fn transition_table_matches_the_proposal_edges() {
        let table: HashSet<(State, State)> = ALLOWED_TRANSITIONS.iter().copied().collect();
        assert_eq!(table.len(), ALLOWED_TRANSITIONS.len());
        assert!(table.contains(&(State::Cancelling, State::Closing)));
        assert!(!table.contains(&(State::Disconnected, State::Ready)));
        assert!(!table.contains(&(State::Session, State::Cancelling)));
    }

    #[test]
    fn frames_tagged_with_a_prior_epoch_are_rejected_without_authority() {
        let mut client = AcpClient::new(ClientConfig::default()).unwrap();
        client.epoch = 7;
        let stale =
            parse_frame(br#"{"jsonrpc":"2.0","id":1,"method":"fs/read_text_file","params":{}}"#)
                .unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        tx.send(Inbound {
            epoch: 6,
            event: InboundEvent::Frame(stale),
        })
        .unwrap();
        let mut connection = Connection::from_streams(
            7,
            Box::new(Cursor::new(Vec::new())),
            Box::new(Vec::new()),
            Budgets::TEST_PROFILE,
        );
        connection.set_inbound_for_test(rx);
        client.conn = Some(connection);
        assert!(matches!(
            client.pump_once(Duration::from_secs(1)),
            Ok(Pumped::Handled)
        ));
        assert_eq!(
            client.events(),
            [ClientEvent::StaleEpochFrame { frame_epoch: 6 }]
        );
        assert_eq!(client.transcript().entries().len(), 0);
    }
}
