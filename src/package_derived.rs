//! Package-bound macro provenance (P007-T02/T04).
//!
//! A package may declare that one of its modules is the expanded output of the
//! isolated macro engine. Resolution then consumes the existing private macro
//! source bundle (`.macro.json` receipt plus its request, manifest and span-map
//! sidecars) as binary evidence and binds it into the lock:
//!
//! * the declared module source IS the receipt's expanded source;
//! * the canonical request (original source, reviewed compiler identity, budget
//!   profile, seed and every digest-pinned input) hashes to the receipt;
//! * the generator, compiler, isolation/worker identity, seed, budgets and every
//!   input are explicitly granted in the package manifest, and anything the
//!   evidence carries beyond those grants is rejected as undeclared authority.
//!
//! This checks that the evidence is internally consistent, exactly bound and
//! within the declared grants. It does not re-run the generator: only an
//! independent rederivation (`UntrustedExpansion::into_verified`) can show that
//! the expanded bytes are the true result of the request. Nothing here executes
//! a process, a macro or a build hook.
use super::{InputKind, Manifest, Resolver, confined, error, join, string};
use crate::{
    digest::sha256_hex,
    macros::{
        GENERATOR_VERSION, InputKind as MacroInputKind, MacroError, MacroLimits,
        expand::{MANIFEST_SCHEMA, MAX_INPUTS, is_sha256_hex},
        wire::{Writer, decode_request, encode_request},
    },
    source::Diagnostic,
};
use std::collections::BTreeMap;

const RECEIPT_SUFFIX: &str = ".macro.json";
const RECEIPT_KIND: &str = "khan-private-macro-source-bundle";
const RECEIPT_KEYS: [&str; 18] = [
    "schema_version",
    "kind",
    "generator",
    "compiler_sha256",
    "source_sha256",
    "expanded_sha256",
    "span_map_sha256",
    "request_sha256",
    "manifest_sha256",
    "derived_source_bundle_sha256",
    "compiler_witness",
    "source",
    "span_map",
    "request",
    "manifest",
    "compiler_checked",
    "publication_authorized",
    "qualification",
];
/// Domain separator of `DerivedSourceBundle::sha256`.
const BUNDLE_DOMAIN: &[u8; 8] = b"KMXBND\x01\0";
const NO_EXTERNAL_GENERATORS: &str = "not-executed-by-this-engine";

/// Evidence disagrees with itself, the receipt or the package.
fn mismatch(message: impl Into<String>) -> Diagnostic {
    error("P207", message)
}
/// Authority the manifest does not grant, or grants differently.
fn authority(message: impl Into<String>) -> Diagnostic {
    error("P208", message)
}
fn macro_error(e: MacroError) -> Diagnostic {
    mismatch(e.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Isolation {
    None,
    ObservedBwrap,
}
impl Isolation {
    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::ObservedBwrap => "observed-bwrap",
        }
    }
}

/// What a manifest grants one generated module. Every field is mandatory so
/// that no generator authority is ever implied.
#[derive(Clone, Debug)]
pub(super) struct Declaration {
    receipt: String,
    isolation: Isolation,
    worker_sha256: Option<String>,
    bwrap_sha256: Option<String>,
    seed: Option<u64>,
    inputs: BTreeMap<String, (MacroInputKind, String)>,
}

#[derive(Default)]
struct Pending {
    receipt: String,
    generator: Option<String>,
    isolation: Option<Isolation>,
    worker_sha256: Option<String>,
    bwrap_sha256: Option<String>,
    seed: Option<Option<u64>>,
    limits: bool,
    inputs: BTreeMap<String, (MacroInputKind, String)>,
}

fn sha_value(value: &str, what: &str) -> Result<String, Diagnostic> {
    if !is_sha256_hex(value) {
        return Err(error("P201", format!("{what} must be a lowercase SHA-256")));
    }
    Ok(value.into())
}
fn input_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Parse the `[generated]` (module -> receipt) and `[grants]`
/// (`module.field` -> value) tables of one manifest.
pub(super) fn parse_declarations(
    sources: &BTreeMap<String, String>,
    generated: BTreeMap<String, String>,
    grants: BTreeMap<String, String>,
) -> Result<BTreeMap<String, Declaration>, Diagnostic> {
    let mut pending = BTreeMap::new();
    for (module, receipt) in generated {
        if !sources.contains_key(&module) {
            return Err(error(
                "P201",
                "generated module must be a declared source module",
            ));
        }
        let receipt = string(&receipt)?;
        confined(&receipt)?;
        if !receipt.ends_with(RECEIPT_SUFFIX) {
            return Err(error(
                "P201",
                "generated receipt must be a .macro.json source bundle receipt",
            ));
        }
        pending.insert(
            module,
            Pending {
                receipt,
                ..Pending::default()
            },
        );
    }
    for (key, value) in grants {
        let (module, field) = key
            .split_once('.')
            .ok_or_else(|| error("P201", "grant key requires module.field"))?;
        let entry = pending.get_mut(module).ok_or_else(|| {
            authority("grant names a module with no [generated] macro declaration")
        })?;
        let value = string(&value)?;
        match field {
            "generator" => {
                if value != GENERATOR_VERSION {
                    return Err(authority(format!(
                        "this compiler vouches only for generator {GENERATOR_VERSION}"
                    )));
                }
                entry.generator = Some(value);
            }
            "isolation" => {
                entry.isolation = Some(match value.as_str() {
                    "none" => Isolation::None,
                    "observed-bwrap" => Isolation::ObservedBwrap,
                    _ => {
                        return Err(error(
                            "P201",
                            "isolation grant must be none or observed-bwrap",
                        ));
                    }
                });
            }
            "worker" => entry.worker_sha256 = Some(sha_value(&value, "worker grant")?),
            "bwrap" => entry.bwrap_sha256 = Some(sha_value(&value, "bwrap grant")?),
            "seed" => {
                entry.seed = Some(if value == "none" {
                    None
                } else {
                    let seed = value
                        .parse::<u64>()
                        .ok()
                        .filter(|seed| seed.to_string() == value)
                        .ok_or_else(|| error("P201", "seed grant must be none or a u64"))?;
                    Some(seed)
                });
            }
            "limits" => {
                if value != "default" {
                    return Err(authority(
                        "only the default macro budgets can be granted to a package",
                    ));
                }
                entry.limits = true;
            }
            _ => {
                let name = field
                    .strip_prefix("input.")
                    .ok_or_else(|| error("P201", "unknown generated-module grant field"))?;
                if !input_name(name) {
                    return Err(error("P201", "invalid granted macro input name"));
                }
                let (kind, sha256) = value
                    .split_once(':')
                    .ok_or_else(|| error("P201", "input grant requires tokens|octets:SHA256"))?;
                let kind = match kind {
                    "tokens" => MacroInputKind::Tokens,
                    "octets" => MacroInputKind::Octets,
                    _ => return Err(error("P201", "unknown macro input kind")),
                };
                if entry.inputs.len() >= MAX_INPUTS {
                    return Err(error("P200", "too many granted macro inputs"));
                }
                entry
                    .inputs
                    .insert(name.into(), (kind, sha_value(sha256, "input grant")?));
            }
        }
    }
    let mut declarations = BTreeMap::new();
    for (module, p) in pending {
        let (Some(_generator), Some(isolation), Some(seed), true) =
            (p.generator, p.isolation, p.seed, p.limits)
        else {
            return Err(authority(format!(
                "generated module {module} requires explicit generator, isolation, seed and limits grants"
            )));
        };
        let observed = isolation == Isolation::ObservedBwrap;
        if observed != (p.worker_sha256.is_some() && p.bwrap_sha256.is_some())
            || (!observed && (p.worker_sha256.is_some() || p.bwrap_sha256.is_some()))
        {
            return Err(authority(format!(
                "generated module {module} must pin worker and bwrap exactly when isolation is observed-bwrap"
            )));
        }
        declarations.insert(
            module,
            Declaration {
                receipt: p.receipt,
                isolation,
                worker_sha256: p.worker_sha256,
                bwrap_sha256: p.bwrap_sha256,
                seed,
                inputs: p.inputs,
            },
        );
    }
    Ok(declarations)
}

/// Provenance bound for one input grant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedInput {
    pub name: String,
    pub kind: &'static str,
    pub sha256: String,
    /// The generator's own record of whether the expansion consumed it.
    pub used: bool,
}

/// The captured bytes of one derived module's bundle.
#[derive(Clone, Copy, Debug)]
pub struct DerivedEvidence<'a> {
    pub expanded: &'a [u8],
    pub request: &'a [u8],
    pub manifest: &'a [u8],
    pub span_map: &'a [u8],
}

/// One macro-derived module as bound into the package lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DerivedModule {
    /// Package root as shown in the lock (`.` for the workspace root).
    pub package: String,
    pub module: String,
    /// Workspace-relative receipt path.
    pub receipt_path: String,
    /// Workspace-relative paths of the expanded source and the receipt's sidecars.
    pub source_path: String,
    pub request_path: String,
    pub manifest_path: String,
    pub span_map_path: String,
    pub receipt_sha256: String,
    pub bundle_sha256: String,
    pub generator: String,
    pub compiler_sha256: String,
    pub isolation: &'static str,
    pub worker_sha256: Option<String>,
    pub bwrap_sha256: Option<String>,
    /// Digest of the canonical request: original source, budgets, seed and inputs.
    pub request_sha256: String,
    pub source_sha256: String,
    pub expanded_sha256: String,
    pub span_map_sha256: String,
    pub manifest_sha256: String,
    pub seed: Option<u64>,
    pub inputs: Vec<DerivedInput>,
}
impl DerivedModule {
    pub(super) fn append_lock(&self, text: &mut String) {
        let optional = |value: &Option<String>| value.clone().unwrap_or_else(|| "none".into());
        text.push_str(&format!(
            "generated\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{NO_EXTERNAL_GENERATORS}\n",
            self.package,
            self.module,
            self.receipt_path,
            self.receipt_sha256,
            self.bundle_sha256,
            self.generator,
            self.compiler_sha256,
            self.isolation,
            optional(&self.worker_sha256),
            optional(&self.bwrap_sha256),
            self.request_sha256,
            self.source_sha256,
            self.expanded_sha256,
            self.span_map_sha256,
            self.manifest_sha256,
            self.seed.map_or_else(|| "none".into(), |seed| seed.to_string()),
        ));
        for input in &self.inputs {
            text.push_str(&format!(
                "grant\t{}\t{}\t{}\t{}\t{}\t{}\n",
                self.package,
                self.module,
                input.name,
                input.kind,
                input.sha256,
                if input.used { "used" } else { "unused" },
            ));
        }
    }
}

struct Receipt {
    generator: String,
    compiler_sha256: String,
    source_sha256: String,
    expanded_sha256: String,
    span_map_sha256: String,
    request_sha256: String,
    manifest_sha256: String,
    bundle_sha256: String,
    source: String,
    span_map: String,
    request: String,
    manifest: String,
}
fn parse_receipt(bytes: &[u8]) -> Result<Receipt, Diagnostic> {
    let value = crate::protocol::parse_json(bytes, 4, 256)
        .map_err(|e| mismatch(format!("macro receipt is not bounded strict JSON: {e}")))?;
    let map = value
        .as_object()
        .filter(|map| {
            map.len() == RECEIPT_KEYS.len() && RECEIPT_KEYS.iter().all(|k| map.contains_key(*k))
        })
        .ok_or_else(|| mismatch("macro receipt has unknown or missing fields"))?;
    if map["schema_version"] != 1 || map["kind"] != RECEIPT_KIND {
        return Err(mismatch("unsupported macro receipt schema or kind"));
    }
    if map["publication_authorized"] != false {
        return Err(authority(
            "macro receipt authorizes publication; private packages grant none",
        ));
    }
    let text = |key: &str| {
        map[key]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| mismatch(format!("macro receipt field {key} must be a string")))
    };
    let digest = |key: &str| {
        let value = text(key)?;
        if !is_sha256_hex(&value) {
            return Err(mismatch(format!(
                "macro receipt field {key} must be a lowercase SHA-256"
            )));
        }
        Ok(value)
    };
    let name = |key: &str| {
        let value = text(key)?;
        confined(&value)
            .ok()
            .filter(|_| !value.contains('/'))
            .ok_or_else(|| mismatch(format!("macro receipt {key} must be a sibling file name")))?;
        Ok(value)
    };
    Ok(Receipt {
        generator: text("generator")?,
        compiler_sha256: digest("compiler_sha256")?,
        source_sha256: digest("source_sha256")?,
        expanded_sha256: digest("expanded_sha256")?,
        span_map_sha256: digest("span_map_sha256")?,
        request_sha256: digest("request_sha256")?,
        manifest_sha256: digest("manifest_sha256")?,
        bundle_sha256: digest("derived_source_bundle_sha256")?,
        source: name("source")?,
        span_map: name("span_map")?,
        request: name("request")?,
        manifest: name("manifest")?,
    })
}

impl Resolver {
    /// Read the declared module's macro bundle as bound evidence and verify it
    /// against the package's grants. Reads only anchored, confined files.
    pub(super) fn bind_derived(
        &mut self,
        package: &str,
        module: &str,
        declaration: &Declaration,
        manifest: &Manifest,
    ) -> Result<DerivedModule, Diagnostic> {
        let receipt_path = join(package, &declaration.receipt);
        self.read(&receipt_path, InputKind::Evidence)?;
        let receipt = parse_receipt(self.files[&receipt_path].bytes())?;
        let directory = receipt_path.rsplit_once('/').map_or("", |(d, _)| d);
        let source_path = join(package, &manifest.sources[module]);
        if join(directory, &receipt.source) != source_path {
            return Err(mismatch(
                "declared module source is not the receipt's expanded source file",
            ));
        }
        let request_path = join(directory, &receipt.request);
        let manifest_path = join(directory, &receipt.manifest);
        let span_map_path = join(directory, &receipt.span_map);
        for path in [&request_path, &manifest_path, &span_map_path] {
            self.read(path, InputKind::Evidence)?;
        }
        verify(
            declaration,
            &receipt,
            Binding {
                package: super::shown(package),
                module,
                receipt_path: &receipt_path,
                source_path: &source_path,
                request_path: &request_path,
                manifest_path: &manifest_path,
                span_map_path: &span_map_path,
                compiler_sha256: &self.compiler_sha256,
                profile: super::language_profile_name(manifest.language_profile),
            },
            Evidence {
                receipt_sha256: self.files[&receipt_path].sha256(),
                expanded: self.files[&source_path].bytes(),
                request: self.files[&request_path].bytes(),
                manifest: self.files[&manifest_path].bytes(),
                span_map: self.files[&span_map_path].bytes(),
            },
        )
    }
}

struct Evidence<'a> {
    receipt_sha256: &'a str,
    expanded: &'a [u8],
    request: &'a [u8],
    manifest: &'a [u8],
    span_map: &'a [u8],
}

/// Where the evidence sits and what the build it must match looks like.
struct Binding<'a> {
    package: &'a str,
    module: &'a str,
    receipt_path: &'a str,
    source_path: &'a str,
    request_path: &'a str,
    manifest_path: &'a str,
    span_map_path: &'a str,
    compiler_sha256: &'a str,
    profile: &'a str,
}

fn verify(
    declaration: &Declaration,
    receipt: &Receipt,
    binding: Binding<'_>,
    evidence: Evidence<'_>,
) -> Result<DerivedModule, Diagnostic> {
    let Binding {
        package,
        module,
        receipt_path,
        source_path,
        request_path,
        manifest_path,
        span_map_path,
        compiler_sha256,
        profile,
    } = binding;
    for (what, bytes, claimed) in [
        (
            "expanded source",
            evidence.expanded,
            &receipt.expanded_sha256,
        ),
        ("span map", evidence.span_map, &receipt.span_map_sha256),
        ("request", evidence.request, &receipt.request_sha256),
        ("manifest", evidence.manifest, &receipt.manifest_sha256),
    ] {
        if sha256_hex(bytes) != *claimed {
            return Err(mismatch(format!(
                "{what} bytes differ from the receipt digest for generated module {module}"
            )));
        }
    }
    let mut bound = Writer::new(BUNDLE_DOMAIN);
    for bytes in [
        evidence.request,
        evidence.expanded,
        evidence.span_map,
        evidence.manifest,
    ] {
        bound.bytes(bytes);
    }
    if sha256_hex(&bound.0) != receipt.bundle_sha256 {
        return Err(mismatch(
            "derived source bundle digest differs from its four captured artifacts",
        ));
    }

    let request = decode_request(evidence.request).map_err(macro_error)?;
    if encode_request(&request).map_err(macro_error)? != evidence.request {
        return Err(mismatch("macro request is not in canonical form"));
    }
    request.validate().map_err(macro_error)?;
    let mut default_budgets = request.clone();
    default_budgets.limits = MacroLimits::default();
    if encode_request(&default_budgets).map_err(macro_error)? != evidence.request {
        return Err(authority(
            "macro request budgets differ from the granted default limits",
        ));
    }
    if receipt.generator != GENERATOR_VERSION {
        return Err(authority(
            "receipt generator differs from the granted generator",
        ));
    }
    if request.compiler_sha256 != receipt.compiler_sha256 {
        return Err(mismatch("request and receipt name different compilers"));
    }
    if request.compiler_sha256 != compiler_sha256 {
        return Err(mismatch(format!(
            "generated module {module} was expanded by compiler {} but this build uses {compiler_sha256}; re-expand it",
            request.compiler_sha256
        )));
    }
    if sha256_hex(request.source.as_bytes()) != receipt.source_sha256 {
        return Err(mismatch(
            "original source in the request differs from the receipt source digest",
        ));
    }
    if request.profile.name() != profile {
        return Err(mismatch(format!(
            "macro request language profile {} differs from the package profile {profile}",
            request.profile.name()
        )));
    }

    if request.seed != declaration.seed {
        return Err(authority(format!(
            "generated module {module} request seed {:?} is not the granted seed {:?}",
            request.seed, declaration.seed
        )));
    }
    for input in &request.inputs {
        match declaration.inputs.get(&input.name) {
            None => {
                return Err(authority(format!(
                    "generated module {module} consumes undeclared input {}",
                    input.name
                )));
            }
            Some((kind, sha256)) if *kind != input.kind || *sha256 != input.sha256 => {
                return Err(authority(format!(
                    "generated module {module} input {} differs from its granted kind/digest",
                    input.name
                )));
            }
            Some(_) => {}
        }
    }
    if let Some(missing) = declaration
        .inputs
        .keys()
        .find(|name| !request.inputs.iter().any(|input| &input.name == *name))
    {
        return Err(authority(format!(
            "granted input {missing} of generated module {module} is absent from the request"
        )));
    }

    let text = std::str::from_utf8(evidence.manifest)
        .map_err(|_| mismatch("macro manifest must be UTF-8"))?;
    let lines: Vec<(&str, &str)> = text
        .lines()
        .map(|line| line.split_once(' ').unwrap_or((line, "")))
        .collect();
    let one = |key: &str| -> Result<&str, Diagnostic> {
        let mut values = lines.iter().filter(|(k, _)| *k == key).map(|(_, v)| *v);
        match (values.next(), values.next()) {
            (Some(value), None) => Ok(value),
            _ => Err(mismatch(format!(
                "macro manifest requires exactly one {key} line"
            ))),
        }
    };
    let seed = request
        .seed
        .map_or_else(|| "none".into(), |seed| seed.to_string());
    for (key, expected) in [
        ("schema", MANIFEST_SCHEMA),
        ("generator", GENERATOR_VERSION),
        ("compiler-sha256", compiler_sha256),
        ("profile", profile),
        ("source-id", request.source_id.as_str()),
        ("source-sha256", receipt.source_sha256.as_str()),
        ("expanded-sha256", receipt.expanded_sha256.as_str()),
        ("span-map-sha256", receipt.span_map_sha256.as_str()),
        ("request-sha256", receipt.request_sha256.as_str()),
        ("seed", seed.as_str()),
        ("external-generators", NO_EXTERNAL_GENERATORS),
    ] {
        if one(key)? != expected {
            return Err(mismatch(format!(
                "macro manifest {key} differs from the bound request/receipt"
            )));
        }
    }
    let isolation = one("os-isolation")?;
    if isolation != declaration.isolation.name() {
        return Err(authority(format!(
            "generated module {module} ran with isolation {isolation}, not the granted {}",
            declaration.isolation.name()
        )));
    }
    let observed = |key: &str, granted: &Option<String>| -> Result<Option<String>, Diagnostic> {
        match granted {
            Some(expected) if one(key)? == expected.as_str() => Ok(Some(expected.clone())),
            Some(_) => Err(authority(format!(
                "generated module {module} {key} differs from the pinned reviewed identity"
            ))),
            None if lines.iter().any(|(k, _)| *k == key) => Err(mismatch(
                "unisolated macro manifest carries an observed sandbox identity",
            )),
            None => Ok(None),
        }
    };
    let worker_sha256 = observed("worker-sha256", &declaration.worker_sha256)?;
    let bwrap_sha256 = observed("bwrap-sha256", &declaration.bwrap_sha256)?;

    let mut recorded = BTreeMap::new();
    for (_, value) in lines.iter().filter(|(k, _)| *k == "input") {
        let parts: Vec<&str> = value.split(' ').collect();
        let [name, kind, sha256, used] = parts[..] else {
            return Err(mismatch("macro manifest input line is malformed"));
        };
        let used = match used {
            "used" => true,
            "unused" => false,
            _ => return Err(mismatch("macro manifest input use flag is malformed")),
        };
        if recorded.insert(name, (kind, sha256, used)).is_some() {
            return Err(mismatch("macro manifest repeats an input"));
        }
    }
    let mut inputs = Vec::new();
    for input in &request.inputs {
        let (kind, sha256, used) = recorded
            .remove(input.name.as_str())
            .ok_or_else(|| mismatch("macro manifest omits a requested input"))?;
        if kind != input.kind.name() || sha256 != input.sha256 {
            return Err(mismatch("macro manifest input differs from the request"));
        }
        inputs.push(DerivedInput {
            name: input.name.clone(),
            kind: input.kind.name(),
            sha256: input.sha256.clone(),
            used,
        });
    }
    if !recorded.is_empty() {
        return Err(authority(
            "macro manifest records an input the request lacks",
        ));
    }

    Ok(DerivedModule {
        package: package.into(),
        module: module.into(),
        receipt_path: receipt_path.into(),
        source_path: source_path.into(),
        request_path: request_path.into(),
        manifest_path: manifest_path.into(),
        span_map_path: span_map_path.into(),
        receipt_sha256: evidence.receipt_sha256.into(),
        bundle_sha256: receipt.bundle_sha256.clone(),
        generator: GENERATOR_VERSION.into(),
        compiler_sha256: compiler_sha256.into(),
        isolation: declaration.isolation.name(),
        worker_sha256,
        bwrap_sha256,
        request_sha256: receipt.request_sha256.clone(),
        source_sha256: receipt.source_sha256.clone(),
        expanded_sha256: receipt.expanded_sha256.clone(),
        span_map_sha256: receipt.span_map_sha256.clone(),
        manifest_sha256: receipt.manifest_sha256.clone(),
        seed: request.seed,
        inputs,
    })
}
