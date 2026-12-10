//! Private common32-wasm-v1 transfer boundary, not a public memory ABI.
use crate::*;
use std::cell::RefCell;

const MAX_TRANSFER: usize = 1_048_576;
const MAX_IMAGE: usize = 131_072;
const MAX_WORDS: usize = 16_384;
const MAX_HOST_LANES: u32 = 64;
const MAX_OUTPUT: usize = 1_048_576;

#[derive(Default)]
struct Host {
    disposed: bool,
    transfer: Option<(usize, Vec<u8>)>,
    session: Option<CpuSession>,
    ticket: Option<Continuation>,
    snapshot: Vec<u8>,
    revision: u32,
    result: Vec<u8>,
}
thread_local! { static HOST: RefCell<Host> = RefCell::new(Host::default()); }

fn error(class: &'static str, message: &'static str) -> VerifyError {
    VerifyError { class, message }
}
fn require(ok: bool, message: &'static str) -> Result<(), VerifyError> {
    if ok {
        Ok(())
    } else {
        Err(error("wasm_host", message))
    }
}

fn decode(raw: &[u8]) -> Result<CpuSession, VerifyError> {
    require(raw.len() >= 88, "truncated admission")?;
    let word = |at: usize| u32::from_le_bytes(raw[at..at + 4].try_into().unwrap());
    let image_len = word(32) as usize;
    let launch = LaunchDescriptor {
        lanes: word(36),
        workgroup_size: word(40),
        workgroups: [word(44), word(48), word(52)],
        quantum: word(56),
        fuel: word(60),
        generation: word(64),
    };
    let lengths = [word(68) as usize, word(72) as usize, word(76) as usize];
    let rows = word(80) as usize;
    let cols = word(84) as usize;
    require((128..=MAX_IMAGE).contains(&image_len), "image ceiling")?;
    require(launch.lanes <= MAX_HOST_LANES, "host lane ceiling")?;
    require(
        lengths.iter().all(|n| *n <= MAX_WORDS) && lengths.iter().sum::<usize>() <= MAX_WORDS,
        "host memory ceiling",
    )?;
    require(
        (rows == 0 && cols == 0) || (rows == launch.lanes as usize && cols <= 64),
        "input shape",
    )?;
    let expected = 88 + image_len + 4 * (lengths.iter().sum::<usize>() + rows * cols);
    require(raw.len() == expected, "exact admission length")?;
    let trusted = TrustedDigest::from_trusted_source(raw[..32].try_into().unwrap());
    let proof = verify(&raw[88..88 + image_len], trusted)?;
    let mut at = 88 + image_len;
    let mut take = |n: usize| {
        let values = (0..n).map(|i| word(at + 4 * i)).collect::<Vec<_>>();
        at += 4 * n;
        values
    };
    let memory = GuestMemory {
        read_only: take(lengths[0]),
        lane_partitioned: take(lengths[1]),
        atomic: take(lengths[2]),
    };
    let initial = (rows != 0).then(|| (0..rows).map(|_| take(cols)).collect());
    CpuSession::new(proof, launch, memory, initial)
}

impl Host {
    fn publish(&mut self, outcome: Option<DispatchOutcome>) -> Result<(), VerifyError> {
        if let Some(outcome) = outcome {
            self.revision = self
                .revision
                .checked_add(1)
                .ok_or_else(|| error("wasm_host", "revision exhaustion"))?;
            self.ticket = outcome.continuation;
            self.snapshot = if self.ticket.is_some() {
                self.session.as_ref().unwrap().snapshot()
            } else {
                Vec::new()
            };
        }
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| error("wasm_host", "no admitted session"))?;
        self.result = serde_json::to_vec(&serde_json::json!({
            "revision": self.revision, "resumable": self.ticket.is_some(), "observation": session.observation()
        })).map_err(|_| error("wasm_host", "observation encoding"))?;
        require(self.result.len() <= MAX_OUTPUT, "observation ceiling")
    }
    fn fail(&mut self, error: VerifyError) -> u32 {
        self.result = serde_json::to_vec(
            &serde_json::json!({"error":{"class":error.class,"message":error.message}}),
        )
        .unwrap();
        1
    }
    fn command(&mut self, op: u32, revision: u32, refill: u32) -> Result<(), VerifyError> {
        require(
            !self.disposed && self.transfer.is_none(),
            "disposed or transfer pending",
        )?;
        let session = self
            .session
            .as_mut()
            .ok_or_else(|| error("wasm_host", "no admitted session"))?;
        let outcome = match op {
            1 => {
                require(
                    revision == 0 && refill == 0 && self.revision == 0,
                    "run order",
                )?;
                Some(session.run()?)
            }
            2 => {
                require(revision == self.revision, "stale/replayed/wrong revision")?;
                let ticket = self
                    .ticket
                    .take()
                    .ok_or_else(|| error("wasm_host", "no resume authority"))?;
                match session.resume(ticket, &self.snapshot, refill) {
                    Ok(outcome) => Some(outcome),
                    Err(failure) => {
                        self.ticket = Some(failure.ticket);
                        return Err(failure.error);
                    }
                }
            }
            3 => {
                require(revision == 0 && refill == 0, "observation arguments")?;
                None
            }
            _ => return Err(error("wasm_host", "unknown command")),
        };
        self.publish(outcome)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn cm_version() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn cm_begin(length: u32) -> u32 {
    HOST.with(|cell| {
        let mut host = cell.borrow_mut();
        if host.disposed
            || host.session.is_some()
            || host.transfer.is_some()
            || !(88..=MAX_TRANSFER).contains(&(length as usize))
        {
            return host.fail(error("wasm_host", "admission order/length"));
        }
        host.result.clear();
        host.transfer = Some((length as usize, Vec::with_capacity(length as usize)));
        0
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cm_write(index: u32, byte: u32) -> u32 {
    HOST.with(|cell| {
        let mut host = cell.borrow_mut();
        if let Some((length, bytes)) = host.transfer.as_mut()
            && byte <= 255
            && index as usize == bytes.len()
            && bytes.len() < *length
        {
            bytes.push(byte as u8);
            return 0;
        }
        host.fail(error("wasm_host", "nonsequential/out-of-range transfer"))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cm_commit() -> u32 {
    HOST.with(|cell| {
        let mut host = cell.borrow_mut();
        let Some((length, bytes)) = host.transfer.take() else {
            return host.fail(error("wasm_host", "no transfer"));
        };
        let result =
            require(length == bytes.len(), "incomplete transfer").and_then(|_| decode(&bytes));
        match result {
            Ok(session) => {
                host.session = Some(session);
                match host.publish(None) {
                    Ok(()) => 0,
                    Err(e) => host.fail(e),
                }
            }
            Err(e) => host.fail(e),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cm_command(op: u32, revision: u32, refill: u32) -> u32 {
    HOST.with(|cell| {
        let mut host = cell.borrow_mut();
        match host.command(op, revision, refill) {
            Ok(()) => 0,
            Err(e) => host.fail(e),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cm_result_len() -> u32 {
    HOST.with(|cell| cell.borrow().result.len() as u32)
}

#[unsafe(no_mangle)]
pub extern "C" fn cm_result_byte(index: u32) -> u32 {
    HOST.with(|cell| {
        cell.borrow()
            .result
            .get(index as usize)
            .map_or(256, |b| u32::from(*b))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn cm_dispose() {
    HOST.with(|cell| {
        *cell.borrow_mut() = Host {
            disposed: true,
            ..Host::default()
        }
    });
}
