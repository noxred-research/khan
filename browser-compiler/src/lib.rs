//! Private source compiler. The frontend, checker, KIR and image verifier are Khan's existing implementations.
use khan::{Diagnostic, Limits, Span, check::LanguageProfile};
use khan_common_vm::{ProducedImage, verify};
use serde::Deserialize;
use std::{cell::RefCell, fmt::Write};

pub const ABI: &str = "khan-source-common32-v1";
pub const PROFILE: &str = "legacy-common32-source-v1";
pub const MAX_SOURCE: usize = 65_536;
pub const MAX_TRANSFER: usize = 400_000;
pub const MAX_OUTPUT: usize = 1_048_576;
const MAX_DIAGNOSTIC: usize = 2048;
#[cfg(target_arch = "wasm32")]
const PRODUCER: &str = env!("KHAN_BROWSER_PRODUCER_SHA256");
#[cfg(not(target_arch = "wasm32"))]
const PRODUCER: &str = "native-development-unpinned";

pub fn limits() -> Limits {
    Limits {
        max_source_bytes: MAX_SOURCE,
        max_tokens: 8192,
        max_depth: 32,
        max_steps: 200_000,
        max_functions: 128,
        max_locals: 128,
        max_stack_items: 512,
    }
}
fn error(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message, Span::default())
}
/// Compile an actual source witness, preserve its Legacy certificate, and return the existing verified producer output.
pub fn compile(source: &str, entry: &str) -> Result<ProducedImage, Diagnostic> {
    if entry.is_empty() || entry.len() > 256 {
        return Err(error("BC001", "entry byte ceiling"));
    }
    let checked = khan::compile_with_profile(source, &limits(), LanguageProfile::Legacy)?;
    let entry_span = checked
        .program()
        .functions
        .iter()
        .find(|f| f.name == entry)
        .map_or(Span::default(), |f| f.span);
    let kir = khan::kir::lower(&checked)?;
    let image = khan_common_vm::source::from_kir(&kir, entry)
        .map_err(|e| Diagnostic::new(e.class, e.message, entry_span))?;
    Ok(image)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    source: String,
    entry: String,
    profile: String,
}
fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        write!(&mut text, "{b:02x}").expect("String write");
    }
    text
}
fn diagnostic(mut e: Diagnostic) -> Vec<u8> {
    let mut length = e.message.len().min(MAX_DIAGNOSTIC);
    while !e.message.is_char_boundary(length) {
        length -= 1;
    }
    e.message.truncate(length);
    serde_json::to_vec(&serde_json::json!({"abi": ABI, "ok": false, "diagnostic": {
        "code": e.code, "message": e.message, "span": {"start": e.span.start, "end": e.span.end}
    }}))
    .expect("diagnostic encoding")
}
fn compile_transfer(bytes: &[u8]) -> Result<Vec<u8>, Diagnostic> {
    let request: Request = serde_json::from_slice(bytes)
        .map_err(|_| error("BC002", "malformed UTF-8 source request"))?;
    if request.profile != PROFILE {
        return Err(error("BC003", "unsupported browser source profile"));
    }
    let image = compile(&request.source, &request.entry)?;
    let proof =
        verify(image.bytes(), image.trusted_digest()).map_err(|e| error(e.class, e.message))?;
    let registers: Vec<u32> = proof.register_types().iter().map(|t| *t as u32).collect();
    let result = serde_json::to_vec(&serde_json::json!({
        "abi": ABI, "ok": true, "profile": PROFILE, "languageProfile": "Legacy",
        "qualification": "pending", "fullLanguage": false, "producerSha256": PRODUCER,
        "sourceSha256": khan::digest::sha256_hex(request.source.as_bytes()), "entry": request.entry,
        "imageHex": hex(image.bytes()), "imageSha256": hex(&image.trusted_digest().bytes()),
        "schemaSha256": hex(&khan_common_vm::SCHEMA_SHA256), "registerTypes": registers,
        "inputRegisters": image.source_inputs(), "imageBytes": image.bytes().len(),
        "limits": {"sourceBytes": MAX_SOURCE, "tokens": 8192, "depth": 32, "steps": 200_000,
            "functions": 128, "locals": 128, "stackItems": 512, "outputBytes": MAX_OUTPUT,
            "memoryBytes": 268_435_456},
        "verificationLimits": {"kirSteps": khan::kir::VerificationLimits::default().max_steps,
            "commonWork": khan_common_vm::MAX_VERIFIER_WORK},
        "capabilities": {"network": false, "hostImports": false, "gpu": false, "sharedMemory": false}
    })).map_err(|_| error("BC004", "result encoding failed"))?;
    if result.len() > MAX_OUTPUT {
        return Err(error("BC004", "result byte ceiling"));
    }
    Ok(result)
}
#[derive(Default)]
struct Host {
    disposed: bool,
    next_revision: u32,
    transfer: Option<(u32, usize, Vec<u8>)>,
    result: Option<(u32, Vec<u8>)>,
}
impl Host {
    fn begin(&mut self, revision: u32, length: u32) -> u32 {
        if self.disposed
            || self.transfer.is_some()
            || revision == 0
            || revision != self.next_revision + 1
            || revision == u32::MAX
            || !(1..=MAX_TRANSFER).contains(&(length as usize))
        {
            return 1;
        }
        // Charge and consume the namespace revision before reserving any transfer storage.
        self.next_revision = revision;
        self.result = None;
        self.transfer = Some((
            revision,
            length as usize,
            Vec::with_capacity(length as usize),
        ));
        0
    }
    fn fail(&mut self, revision: u32, e: Diagnostic) -> u32 {
        self.transfer = None;
        self.result = Some((revision, diagnostic(e)));
        1
    }
    fn write(&mut self, revision: u32, index: u32, byte: u32) -> u32 {
        let Some((active, length, bytes)) = self.transfer.as_mut() else {
            return 1;
        };
        if *active != revision {
            return 1;
        }
        if byte > 255 || index as usize != bytes.len() || bytes.len() >= *length {
            return self.fail(
                revision,
                error("BC005", "nonsequential or out-of-range transfer"),
            );
        }
        bytes.push(byte as u8);
        0
    }
    fn commit(&mut self, revision: u32) -> u32 {
        if self.transfer.as_ref().is_none_or(|t| t.0 != revision) {
            return 1;
        }
        let (_, length, bytes) = self.transfer.take().expect("active transfer");
        if bytes.len() != length {
            return self.fail(revision, error("BC005", "incomplete transfer"));
        }
        match compile_transfer(&bytes) {
            Ok(result) => {
                self.result = Some((revision, result));
                0
            }
            Err(e) => self.fail(revision, e),
        }
    }
}
thread_local! { static HOST: RefCell<Host> = RefCell::new(Host::default()); }
fn mutate(action: impl FnOnce(&mut Host) -> u32) -> u32 {
    HOST.with(|cell| {
        cell.try_borrow_mut()
            .map_or(2, |mut host| action(&mut host))
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn bc_version() -> u32 {
    1
}
#[unsafe(no_mangle)]
pub extern "C" fn bc_identity_byte(index: u32) -> u32 {
    PRODUCER
        .as_bytes()
        .get(index as usize)
        .map_or(256, |b| u32::from(*b))
}
#[unsafe(no_mangle)]
pub extern "C" fn bc_begin(revision: u32, length: u32) -> u32 {
    mutate(|h| h.begin(revision, length))
}
#[unsafe(no_mangle)]
pub extern "C" fn bc_write(revision: u32, index: u32, byte: u32) -> u32 {
    mutate(|h| h.write(revision, index, byte))
}
#[unsafe(no_mangle)]
pub extern "C" fn bc_commit(revision: u32) -> u32 {
    mutate(|h| h.commit(revision))
}
#[unsafe(no_mangle)]
pub extern "C" fn bc_result_len(revision: u32) -> u32 {
    HOST.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|h| {
                h.result
                    .as_ref()
                    .filter(|(r, _)| !h.disposed && *r == revision)
                    .map(|(_, b)| b.len() as u32)
            })
            .unwrap_or(u32::MAX)
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn bc_result_byte(revision: u32, index: u32) -> u32 {
    HOST.with(|cell| {
        cell.try_borrow()
            .ok()
            .and_then(|h| {
                h.result
                    .as_ref()
                    .filter(|(r, _)| !h.disposed && *r == revision)
                    .and_then(|(_, b)| b.get(index as usize))
                    .map(|b| u32::from(*b))
            })
            .unwrap_or(256)
    })
}
#[unsafe(no_mangle)]
pub extern "C" fn bc_dispose() -> u32 {
    mutate(|h| {
        *h = Host {
            disposed: true,
            ..Host::default()
        };
        0
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_revision_cannot_replay_or_replace_live_result() {
        let mut host = Host::default();
        assert_eq!(host.begin(1, MAX_TRANSFER as u32 + 1), 1);
        assert_eq!(host.begin(1, 1), 0);
        assert_eq!(host.write(1, 1, 0), 1);
        assert_eq!(host.begin(1, 1), 1);
        let prior = host.result.as_ref().unwrap().1.clone();
        assert_eq!(host.commit(1), 1);
        assert_eq!(host.write(2, 0, 0), 1);
        assert_eq!(host.result.as_ref().unwrap().1, prior);
        assert_eq!(host.begin(2, 1), 0);
        assert_eq!(host.write(2, 0, 255), 0);
        assert_eq!(host.commit(2), 1);
        assert!(
            String::from_utf8(host.result.unwrap().1)
                .unwrap()
                .contains("BC002")
        );
    }
    #[test]
    fn transfer_rejects_duplicate_fields_and_nonselected_profile() {
        for bytes in [
            br#"{"source":"","source":"","entry":"main","profile":"legacy-common32-source-v1"}"#
                .as_slice(),
            br#"{"source":"fn main(){}","entry":"main","profile":"full"}"#.as_slice(),
        ] {
            assert!(compile_transfer(bytes).is_err());
        }
    }
}
