# ACP client (text/suggestions-only profile)

**Status:** experimental library; test-profile budgets pending owner approval; no CLI entry point.
**Parent proposal:** the agent client protocol proposal (internal design record; Proposed, not approved).
**Code:** `khan/src/acp/` (Linux only, `#[cfg(target_os = "linux")] pub mod acp;`).
**Tests:** `khan/tests/acp_client.rs`, fixture peer `khan/tests/fixtures/acp/peer.py`.
**Evidence:** `khan/evidence/acp/transcripts-v1/` (+ `manifest.json`).

## What this is, and is not

This is the part of an Agent Client Protocol (ACP) client that needs no owner trust or consent
decision: a hash-pinned schema validator, a bounded newline-delimited JSON-RPC 2.0 transport, a
lifecycle state machine, grant re-checking, refusal of every client service, and owned-child
launch/cleanup.

- **Nothing here is interoperability with any real agent.** No third-party ACP agent was
  launched, installed, logged into or contacted. The only peer ever launched is the in-repo
  scripted fixture, and only by tests.
- **Nothing reaches the library from a CLI.** There is no `khan acp` subcommand, no language-server
  or REPL hook. Launching a real agent is an owner decision (see *Owner decisions still required*).
- **ACP is a trusted-subprocess protocol.** The limits below are limits on what *this client*
  discloses or performs. They do not stop a launched agent from using its own host authority.
- **Budgets are test-profile defaults.** Every numeric budget is a conservative value chosen by
  the implementer so the fixture suite is bounded. None is owner-approved.

## Schema snapshot and validator

The stable research snapshot `schema-v1.25.0` is vendored under `khan/schemas/acp/`:

| File | SHA-256 | Bytes |
|---|---|---|
| `schema-v1.25.0.json` (release asset `schema.json`) | `4bcd1d2051ff7ed379bd9b234fb9b09c5ab9245478698e9fab805bd9b52a33a6` | 255170 |
| `meta-v1.25.0.json` (release asset `meta.json`) | `061edb6efa8fb2aa2792459a86ec7268de5fe665bba48b2ffe7939df01481f88` | 1159 |

`pin-v1.25.0.json` records source URLs, digests, byte counts and the fetch date (2026-11-15). It
states explicitly that this is a **research snapshot, not an SDK pin, not an agent pin and not an
approved dependency**. `schema.unstable.json` is not used or vendored.

`Schema::load()` embeds both files with `include_bytes!`, re-hashes them and fails with the typed
error `snapshot_hash_mismatch` if either differs; no validator exists after a mismatch. The
tests re-verify the embedded bytes, the on-disk files and the pin manifest, and exercise a
tampered copy.

### Validator

A bounded JSON Schema (draft 2020-12 subset) evaluator over `serde_json::Value`. At load it audits
every schema position in the snapshot and refuses any keyword outside the supported set
(`schema_keyword_unsupported`), so a future snapshot using more of the language cannot be
validated silently with less.

| Keyword | Handling |
|---|---|
| `$ref` | only `#/$defs/<name>`; every ref is resolved at load |
| `type` | string or array of `object`, `array`, `string`, `boolean`, `null`, `number`, `integer` |
| `properties`, `required`, `additionalProperties` (bool or schema), `items` | as specified |
| `enum`, `const` | value equality |
| `anyOf`, `oneOf` (exactly one), `allOf`, `not` | as specified |
| `minimum`, `maximum`, `minLength` | as specified |
| `unevaluatedProperties` | only `true` (no-op); any other value fails the load audit |
| `format` | annotation, except integer widths `int32`, `int64`, `uint16`, `uint32`, `uint64`, which are range-checked |
| `description`, `title`, `default`, `discriminator`, `$schema`, `$defs`, `x-*` | annotations |

Bounds (test-profile defaults): depth 64, 200 000 schema/value visits per validation. Exceeding
either gives `validation_budget_exceeded`. Violations are `schema_violation` with a JSON-pointer
style path. Nothing panics; every failure is an `AcpError`.

### Message-to-schema map

Derived from the snapshot's `x-side` / `x-method` annotations (`Schema::method_table()`); a test
asserts that every row below is exactly what the snapshot yields. `x-side` names the side that
*handles* the method: `agent` rows are what the client sends (requests/notifications) and
receives (responses); `client` rows are what the agent sends and the client answers.

| Handler | Method | Request definition | Response definition | Notification definition |
|---|---|---|---|---|
| agent | `authenticate` | `AuthenticateRequest` | `AuthenticateResponse` | — |
| agent | `initialize` | `InitializeRequest` | `InitializeResponse` | — |
| agent | `logout` | `LogoutRequest` | `LogoutResponse` | — |
| agent | `session/cancel` | — | — | `CancelNotification` |
| agent | `session/close` | `CloseSessionRequest` | `CloseSessionResponse` | — |
| agent | `session/delete` | `DeleteSessionRequest` | `DeleteSessionResponse` | — |
| agent | `session/list` | `ListSessionsRequest` | `ListSessionsResponse` | — |
| agent | `session/load` | `LoadSessionRequest` | `LoadSessionResponse` | — |
| agent | `session/new` | `NewSessionRequest` | `NewSessionResponse` | — |
| agent | `session/prompt` | `PromptRequest` | `PromptResponse` | — |
| agent | `session/resume` | `ResumeSessionRequest` | `ResumeSessionResponse` | — |
| agent | `session/set_config_option` | `SetSessionConfigOptionRequest` | `SetSessionConfigOptionResponse` | — |
| agent | `session/set_mode` | `SetSessionModeRequest` | `SetSessionModeResponse` | — |
| client | `elicitation/complete` | — | — | `CompleteElicitationNotification` |
| client | `elicitation/create` | `CreateElicitationRequest` | `CreateElicitationResponse` | — |
| client | `fs/read_text_file` | `ReadTextFileRequest` | `ReadTextFileResponse` | — |
| client | `fs/write_text_file` | `WriteTextFileRequest` | `WriteTextFileResponse` | — |
| client | `session/request_permission` | `RequestPermissionRequest` | `RequestPermissionResponse` | — |
| client | `session/update` | — | — | `SessionNotification` |
| client | `terminal/create` | `CreateTerminalRequest` | `CreateTerminalResponse` | — |
| client | `terminal/kill` | `KillTerminalRequest` | `KillTerminalResponse` | — |
| client | `terminal/output` | `TerminalOutputRequest` | `TerminalOutputResponse` | — |
| client | `terminal/release` | `ReleaseTerminalRequest` | `ReleaseTerminalResponse` | — |
| client | `terminal/wait_for_exit` | `WaitForTerminalExitRequest` | `WaitForTerminalExitResponse` | — |
| protocol | `$/cancel_request` | — | — | `CancelRequestNotification` |

The snapshot root is `anyOf [Agent, Client, ProtocolLevel]`, where `Agent` is a message **sent by
the agent** and `Client` a message **sent by the client**. Because the snapshot's `params` and
`result` unions end in permissive extension members (`ExtRequest`, `ExtResponse`, `{}`), the root
check alone is loose; every message is therefore also validated against its method-specific
definition.

**Inbound (agent to client)** — every frame is first validated against root `Agent`, then:

| Kind | Further validation | Failure |
|---|---|---|
| Response to `initialize` | `result` against `InitializeResponse`, then `protocolVersion == 1` | `schema_violation` / `unsupported_protocol_version`, client `Unavailable`, child reaped |
| Response to `session/new` | `NewSessionResponse` (non-empty `sessionId`) | close |
| Response to `session/prompt` | `PromptResponse` (`stopReason` one of 5) | close |
| Response to `session/close` | `CloseSessionResponse` | ignored during close |
| Any error response | `error` against `Error` | close (or typed `agent_error` / `authentication_required` for `-32000`) |
| Request `session/request_permission` | `params` against `RequestPermissionRequest` | `-32602` answer if invalid; `sessionId` must equal the active session (else close) |
| Requests `fs/read_text_file`, `fs/write_text_file`, `terminal/*`, `elicitation/create` | `params` against the request definition above | `-32602` answer if invalid, else refused (below) |
| Any other request method | none | answered `-32601`, event `UnknownMethod` |
| Notification `session/update` | `params` against `SessionNotification` (its `update` is a `oneOf` over 14 `sessionUpdate` variants) | close; `sessionId` must equal the active session |
| Notifications `elicitation/complete`, `$/cancel_request` | `CompleteElicitationNotification`, `CancelRequestNotification` | close; otherwise ignored (event) |
| Any other notification | none | ignored (event) |

**Outbound (client to agent)** — every frame is validated against root `Client` and its member
against the definition below *before* it is queued; a failure is a typed error and nothing is
sent.

| Frame | Member | Definition |
|---|---|---|
| `initialize` request | `params` | `InitializeRequest` |
| `session/new` request | `params` | `NewSessionRequest` |
| `session/prompt` request | `params` | `PromptRequest` |
| `session/close` request | `params` | `CloseSessionRequest` |
| `session/cancel` notification | `params` | `CancelNotification` |
| answer to `session/request_permission` | `result` | `RequestPermissionResponse` |
| every refusal / method-not-found / invalid-params answer | `error` | `Error` |

Definition names are looked up from the snapshot's `x-method`/`x-side` index at run time, not
hard-coded.

## Transport

UTF-8 newline-delimited JSON-RPC 2.0 over the child's stdout/stdin — one JSON value per line, no
embedded raw newlines, **not** `Content-Length` framing. The parser never guesses another framing.

| Condition | Typed error | Effect |
|---|---|---|
| line exceeds `max_frame_bytes` before a newline arrives | `frame_too_large` | close |
| blank line | `empty_frame` | close |
| invalid UTF-8 | `invalid_utf8` | close |
| first non-space byte is not `{` or `[` (banner, log line) | `stdout_noise` | close |
| JSON syntax error or trailing data | `invalid_json` | close |
| any object in the frame repeats a key (top level, nested in `params`/`result`, inside an array element; `id`, `method`, `jsonrpc` included) | `duplicate_json_key` | close |
| JSON depth (64), token (100 000) or size (1 MiB) budget exceeded | `json_budget_exceeded` | close |
| not `jsonrpc: "2.0"`, batch array, bad `id`, both/neither of `result`/`error` | `invalid_envelope` | close |
| EOF with a partial line | `truncated_frame` | close |
| EOF between frames | `unexpected_eof` | close |
| response `id` never issued (or `null`) | `unknown_response_id` | close |
| second response for an answered `id` | `duplicate_response_id` | close |
| agent reuses a request `id` | `duplicate_request_id` | close |
| inbound bytes/frames, rendered updates or agent requests over budget | `output_exhausted` | close |
| outbound frame over `max_frame_bytes`, or outbound queue full | `outbound_too_large` / `output_exhausted` | nothing sent |
| a frame tagged with a prior connection epoch | `StaleEpochFrame` event | dropped, no authority |
| update/permission naming another session | `wrong_session` | close |

"close" means: revoke every grant, close stdin, kill and reap the launched child (and its proven
descendants, see below), state to `Disconnected` (or `Unavailable` during initialize).

JSON is parsed by the bounded, duplicate-key-rejecting parser `protocol::parse_json` (depth and
token budgets), so no member of any inbound frame can be silently overridden by a later one. The
schema/meta snapshot loader uses the same parser after the hash check. The parser reports its typed
conditions as messages; `parse_strict_json` maps them and a test pins the mapping.

### Budgets (TEST-PROFILE DEFAULTS — pending owner approval, not approved)

| Budget | Value | Meaning |
|---|---|---|
| `max_frame_bytes` | 1 MiB | longest line, either direction |
| `max_total_inbound_bytes` | 16 MiB | per connection |
| `max_inbound_frames` | 20 000 | per connection |
| `inbound_queue_frames` / `outbound_queue_frames` | 64 / 16 | bounded channels |
| `max_stderr_bytes` | 64 KiB | retained stderr; the rest is drained and counted |
| `max_agent_requests` | 1024 | answered per connection |
| `max_rendered_updates` | 2048 | per connection |
| `max_rendered_text_bytes` | 8 KiB | per rendered text field |
| `max_prompt_text_bytes` | 128 KiB | one prompt (instruction + selection + framing) |
| `max_events` | 1024 | audit events |
| `initialize_timeout` / `session_new_timeout` | 10 s / 10 s | |
| `cancel_deadline` | 5 s | prompt response after `session/cancel` |
| `close_timeout` | 2 s | `session/close` response |
| `process_grace` | 1 s | leader exit after stdin closes, before the group kill |
| `STDERR_DRAIN_WAIT` | 250 ms | after the kill, wait for the stderr drain thread to reach EOF before reading the capture |
| validation depth / steps | 64 / 200 000 | |
| `MAX_TRANSCRIPT_ENTRIES` | 8192 | |
| `MAX_EXECUTABLE_HASH_BYTES` | 512 MiB | identity hashing bound |
| `JSON_MAX_DEPTH` / `JSON_MAX_TOKENS` | 64 / 100 000 | per frame (and per snapshot file) |
| `MAX_SCANNED_PROCESSES` | 65 536 | `/proc` entries inspected per cleanup scan |
| `MAX_SWEEP_ROUNDS` | 8 | freeze rounds before the kill |
| `SWEEP_SETTLE_WAIT` | 1 s | wait for killed descendants to die before counting survivors |

## Lifecycle

States: `Disconnected`, `Initializing`, `Unavailable`, `Authentication`, `Ready`, `Session`,
`Prompting`, `Cancelling`, `Closing`. Edges are exactly the proposal's diagram plus two documented
extensions, listed in `client::ALLOWED_TRANSITIONS` and asserted by every scenario:

- `Ready -> Authentication`: the agent answered `session/new` with `auth_required` (`-32000`).
  No login is implemented, so `Authentication -> Unavailable` follows with the typed error
  `authentication_required`. `authenticate` is never sent; `auth.terminal` is never advertised.
- `Ready -> Closing`: disconnect or failure before a session exists.

Behavior:

- Each connection gets a fresh, strictly increasing **epoch**. Reader frames carry their epoch;
  frames from another epoch are dropped without authority. Request ids restart per connection and
  are validated against the outstanding set.
- `initialize` sends exactly `{"protocolVersion": 1, "clientCapabilities": {}}` (no `clientInfo`).
  An agent `protocolVersion != 1` is rejected, the connection closed, state `Unavailable`.
- `session/new` sends the caller's absolute `cwd` (relative cwd: `cwd_not_absolute`, nothing sent)
  and `mcpServers: []`. One session, one outstanding prompt.
- `session/prompt` is sent only through `prompt_start`, which re-checks the grant immediately
  before sending. Completion is the response with `stopReason`, mapped to `end_turn`,
  `max_tokens`, `max_turn_requests`, `refusal`, `cancelled`; a JSON-RPC error response is
  `PromptEnd::AgentError`. A tool's `completed` status never completes a prompt.
- `session/update` is rendered as inert agent-reported data: control and bidirectional characters
  are escaped, text is bounded, locations are shown not opened, diffs keep path and sizes only.
  Updates outside a turn are kept separately (`idle_updates`, via `poll`).
- **Cancel** (`begin_cancel` / `cancel`): revoke grants, answer every queued permission request
  `cancelled`, send `session/cancel`, enter `Cancelling`. The prompt must end with a response
  (normally `stopReason: cancelled`) before `cancel_deadline`; otherwise `cancel_timeout`, state
  `Closing`, child killed. Late updates are kept, flagged `after_cancel`. Permission requests
  arriving while cancelling are answered `cancelled`. `revoke_grants` during a turn cancels it.
- **Close**: revoke grants first, cancel outstanding work, send `session/close` **only if**
  `agentCapabilities.sessionCapabilities.close` was negotiated, otherwise rely on stdin EOF and
  child cleanup; then kill/reap and `Disconnected`.
- **EOF or protocol failure**: revoke everything, mark the prompt interrupted, kill/reap.
- **Reconnect** needs a fresh `connect` (new epoch, fresh `initialize`) and a fresh
  `session/new`. Prompts, selections, approvals and grants are never replayed.
- `session/load` and `session/resume` are not implemented: `unsupported_by_profile`.
- An agent-reported edit, delete, move or diff sets the review flag
  (`unexpected_agent_edit` event, `PromptOutcome::unexpected_edit_reports`). The edit is never
  applied; further prompts fail with `review_required` until `acknowledge_review`.

## Disclosure grants

`DisclosureGrant` is client-local bookkeeping. Fields: agent identity (executable path, SHA-256
of the executable, SHA-256 of argv), connection epoch, session id, document identity (canonical
file path, or an explicit buffer id), selected byte range, SHA-256 of the exact selected bytes,
document version, expiry (ms), byte cap, the exact approved text, optional user-approved label.

Immediately before a send the client checks, in order: grant known, not revoked, not consumed,
epoch, session, agent identity, expiry, range length equals approved text length, digest of the
approved text equals the grant digest, byte cap, then the editor's live view (document available,
same identity, same version, same digest of the range). Any failure is a typed
`grant_*` refusal and **nothing is sent**; a success consumes the grant. The prompt text is
`instruction`, then the fenced approved selection (label and range only if the grant carries them);
nothing else (no adjacent text, buffer, path, environment) is added.
`DocumentIdentity::file` resolves symlinks, `.` and `..`; a basename is not an identity.

## Refused authority

Every agent-to-client request outside session updates is answered with a schema-valid JSON-RPC
error and recorded; none is performed.

| Agent request | Answer | Event |
|---|---|---|
| `fs/read_text_file`, `fs/write_text_file` | error `-32601` (capability not advertised) | `DeniedAuthority { FileRead / FileWrite }` |
| `terminal/create`, `output`, `release`, `wait_for_exit`, `kill` | `-32601` | `DeniedAuthority { Terminal }` |
| `elicitation/create` | `-32601` | `DeniedAuthority { Elicitation }` |
| any of the above with invalid `params` | `-32602` | `InvalidParams` |
| unknown method | `-32601` | `UnknownMethod` |
| `session/request_permission` | `selected` + the offered `reject_once` option id, else `reject_always`, else `outcome: cancelled` | `PermissionRejected` / `PermissionCancelled` |

Never an `allow_*` option and never a synthesized option id. `PermissionPolicy::Defer` queues
requests instead; with no approval path in this profile they resolve only as `cancelled` (on
cancel, close, failure or `$/cancel_request`). Tool calls, diffs and locations are inert data.
There is no agent installer, no provider key, no network and no login code in this module.

## Process launch and cleanup

`LaunchSpec { executable (absolute), argv, working_dir (absolute), env }`; the child is spawned
directly (no shell, no `PATH` lookup) with a cleared environment plus only the names in
`EnvPolicy::inherit` (if set here) and literal `EnvPolicy::set` pairs. stderr is drained by a
separate thread into a bounded buffer and never parsed. The executable's SHA-256 and the argv
digest form the `AgentIdentity` that grants bind to.

Three things are arranged at spawn:

1. the child leads its own process group (`process_group(0)`);
2. the child is made a **child subreaper** (`prctl(PR_SET_CHILD_SUBREAPER)` in the pre-exec hook;
   preserved across `execve`, not inherited by forks), so an orphaned descendant re-parents to the
   agent, not to init, and stays in the agent's parent chain for as long as the agent lives. The
   client process itself is not changed;
3. a random 128-bit token is added to the child environment as `KHAN_ACP_LAUNCH_TOKEN`. The
   environment policy cannot set or inherit that name (`launch_refused`).

### Cleanup (`descendants.rs`)

On close, EOF, protocol failure, timeout and cancel-deadline the client closes stdin, waits up to
`process_grace`, then **SIGSTOPs the leader** (so it cannot fork during the sweep), then repeatedly
freezes and finally SIGKILLs every process *proven* to belong to the launch, then SIGKILLs the
leader's group and reaps the leader. A process is proven by at least one of:

- it is in the leader's process group;
- its `ppid` chain in `/proc` reaches the leader (this covers a `setsid()` grandchild and a
  double-forked daemon re-parented to the subreaper leader);
- its initial environment (`/proc/<pid>/environ`) carries this launch's token (this finds a
  descendant that outlived the leader).

Command names, executables and arguments are never used, so a same-name process is not touched,
nor is a different launch (different token, different parent chain). A target's identity is
`(pid, starttime)`; signals go through `pidfd_send_signal` after the identity is re-checked, so a
recycled pid is not signalled (without `pidfd` support the fallback is a `kill(2)` by number with a
small pid-reuse window). `CleanupReport` carries `descendants_killed` and `survivors`.

**Tested** (fixture scenarios, real child processes): a same-group grandchild; a grandchild that
`setsid()`s into its own group (escapes `killpg`); a double-forked daemon, including one that
scrubbed its environment, while the leader is alive; a double-forked or `setsid` daemon that
outlives a leader that exited on its own (found by token); and that a same-name process, another
launch's leader and another launch's descendant survive.

**Not guaranteed**:

- a descendant that scrubbed the token **and** is orphaned after the leader died, or that
  otherwise left the leader's tree (e.g. asked a service manager to start it). A test pins this
  escape: such a process is left alone, not claimed;
- processes of another uid, and any environment without `/proc` or `pidfd`; Linux only;
- a race: a descendant created and re-parented between the final scan and the kill is reported
  as a survivor if still alive after `SWEEP_SETTLE_WAIT`, not hidden;
- provider-side or remote work started by the agent; this is supervision, not a sandbox (no pid
  namespace or cgroup is used: neither is reachable without privileges or an external service
  manager from this library).

Reader/stderr threads are detached and end when their pipes close.

## Evidence

`khan/evidence/acp/transcripts-v1/` holds, per retained scenario, `<name>.client.jsonl` (the
client's sanitized frame transcript) and `<name>.peer.jsonl` (the fixture peer's own ordered
capture: received lines, sent lines, notes; sent-frame byte counts are dropped because they depend on the run directory). Sanitization: prompt text is replaced by byte length
and SHA-256; oversize strings are digested; the per-run temp directory is rewritten to the literal
`<RUN_DIR>`; per-run values (pids, environment names) are dropped. The seeded sentinels (`ACP-SECRET-SENTINEL-…`, `ACP-ADJACENT-SOURCE-SENTINEL-…`,
and the approved selection text) are asserted absent from every retained file and from every
client-to-agent frame. `manifest.json` records SHA-256 and size of each transcript, the test
command, the `khan` git head at generation time, the snapshot digests and the fixture peer digest.

The test `committed_transcripts_regenerate_identically_and_match_the_manifest` re-runs the
retained scenarios and compares byte for byte. Regenerate after a reviewed behavior change:

```text
KHAN_ACP_REGENERATE_EVIDENCE=1 cargo test -p khan --test acp_client committed_transcripts
```

The harness is itself checked: stub clients that auto-approve a permission request, serve
`fs/read_text_file`, or disclose adjacent source are run against the fixture and the same
assertion functions must fail for them.

Run: `cargo test -p khan --test acp_client` and `cargo test -p khan --lib acp`.

## Fixture scenarios

`peer.py` scenarios: `happy` (initialize v1, `session/new`, streamed chunks, plan, tool call,
`end_turn`, negotiated/absent `session/close`), `permission` (three option sets), `authority`
(fs, terminal, elicitation, unknown, invalid-params probes), `unsupported-major`, `auth-terminal`,
`bad-initialize-error`, `malformed` (banner, bad JSON, invalid UTF-8, wrong envelope, batch,
missing id, both result and error, blank line, schema-invalid, oversized line, partial line then
EOF; unknown id, duplicate id, wrong session, replayed prior-connection session, bad update, bad
stop reason, flood, stderr flood), `cancel` (confirmed, with a pending permission), `cancel-ignored`,
`eof-mid-prompt`, `unexpected-edit`, `orphan` (lingering leader plus same-group grandchild),
`descendants` (`how` = `same-group`, `setsid`, `double-fork`, `scrub`; `exit=1` makes the leader
exit by itself), duplicate-key frames in `malformed` (`dup-top`, `dup-id`, `dup-method`,
`dup-nested`, `dup-array`, `dup-params`), `idle-update`, `silent`. Stale-grant, expiry,
revocation, reconnect and epoch checks run against
the same peer with no prompt reaching it.

## Owner decisions still required

None of the following is decided by this module; each blocks launching a real agent.

1. **Agent and client selection:** reuse an existing ACP client or this one; which independently
   installed agent; supported platforms (this module is Linux-only).
2. **Trusted process or OS sandbox:** whether ordinary trusted-subprocess exposure is acceptable
   or an OS boundary (filesystem, network, descendants) is mandatory.
3. **Numeric budgets:** approve or replace every test-profile default in the budget table, and
   the cleanup grace/termination policy and descendant policy.
4. **Disclosure limits:** per-grant byte cap, expiry, whether a label/path may be disclosed,
   whether diagnostics or other context may ever be offered.
5. **Environment and credential policy:** which variables, if any, the agent may inherit; where
   agent credentials live; no forwarding of CI, signing, deployment or website secrets.
6. **Log retention:** whether any transcript, stderr or protocol dump may be kept outside tests,
   for how long, with whose consent.
7. **Authentication:** whether any agent-driven login flow may ever be supported (this module
   reports `authentication_required` and never logs in).
8. **Session load/resume, richer content and concurrency:** each needs its own proposal; embedded
   resources, images, audio, additional client capabilities, more than one session or prompt.
9. **Real-agent interoperability:** the pinned real agent, its sanitized trace and qualification
   evidence, and whether an SDK or this schema snapshot is the compatibility pin.
10. **Schema pin:** `schema-v1.25.0` is a research snapshot; promote, replace or drop it.
