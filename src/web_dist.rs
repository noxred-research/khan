//! Web-dist producer: writes a directory holding `khan.web.json` and content-hashed runtime assets
//! (ADR-K028, PLAN-P011-T01). The schema is `khan/schemas/v1/khan-web-manifest.schema.json`; the strict loader-side
//! validator is `khan/web/web-manifest.mjs`. This module emits the env-ABI world (the scalar/resource schema 1
//! profiles) with one module per CPU feature set; every Wasm module is inspected before it is listed.
use crate::digest::sha256_hex;
use crate::wasm_features::{FeatureSet, Inspection, ScanOptions, release_scan, verify_module};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Runtime sources embedded from the web loader tree: `(source file, output directory, output stem)`.
/// The closure of relative imports from `web-loader.mjs` and `scalar-worker.mjs` must be a subset of this table.
const SOURCES: &[(&str, &str, &str, &str)] = &[
    (
        "web-loader.mjs",
        "js",
        "loader",
        include_str!("../web/web-loader.mjs"),
    ),
    (
        "web-manifest.mjs",
        "js",
        "web-manifest",
        include_str!("../web/web-manifest.mjs"),
    ),
    (
        "kernel-package.mjs",
        "js",
        "kernel-package",
        include_str!("../web/kernel-package.mjs"),
    ),
    (
        "wasm-features.mjs",
        "js",
        "wasm-features",
        include_str!("../web/wasm-features.mjs"),
    ),
    (
        "wasm-opcodes.json",
        "js",
        "wasm-opcodes",
        include_str!("../web/wasm-opcodes.json"),
    ),
    (
        "wasm-runtime.mjs",
        "js",
        "wasm-runtime",
        include_str!("../web/wasm-runtime.mjs"),
    ),
    (
        "wasm-binary.mjs",
        "js",
        "wasm-binary",
        include_str!("../web/wasm-binary.mjs"),
    ),
    (
        "wasm-shared-contract.mjs",
        "js",
        "wasm-shared-contract",
        include_str!("../web/wasm-shared-contract.mjs"),
    ),
    (
        "buffer-runtime.mjs",
        "js",
        "buffer-runtime",
        include_str!("../web/buffer-runtime.mjs"),
    ),
    (
        "partial-buffer-runtime.mjs",
        "js",
        "partial-buffer-runtime",
        include_str!("../web/partial-buffer-runtime.mjs"),
    ),
    (
        "partial-descriptor.mjs",
        "js",
        "partial-descriptor",
        include_str!("../web/partial-descriptor.mjs"),
    ),
    (
        "partial-layout-contract.mjs",
        "js",
        "partial-layout-contract",
        include_str!("../web/partial-layout-contract.mjs"),
    ),
    (
        "octet-buffer-runtime.mjs",
        "js",
        "octet-buffer-runtime",
        include_str!("../web/octet-buffer-runtime.mjs"),
    ),
    (
        "octet-descriptor.mjs",
        "js",
        "octet-descriptor",
        include_str!("../web/octet-descriptor.mjs"),
    ),
    (
        "octet-layout-contract.mjs",
        "js",
        "octet-layout-contract",
        include_str!("../web/octet-layout-contract.mjs"),
    ),
    (
        "octet-json.mjs",
        "js",
        "octet-json",
        include_str!("../web/octet-json.mjs"),
    ),
    (
        "lexical-buffer-runtime.mjs",
        "js",
        "lexical-buffer-runtime",
        include_str!("../web/lexical-buffer-runtime.mjs"),
    ),
    (
        "lexical-contract.mjs",
        "js",
        "lexical-contract",
        include_str!("../web/lexical-contract.mjs"),
    ),
    (
        "returned-buffer-runtime.mjs",
        "js",
        "returned-buffer-runtime",
        include_str!("../web/returned-buffer-runtime.mjs"),
    ),
    (
        "returned-contract.mjs",
        "js",
        "returned-contract",
        include_str!("../web/returned-contract.mjs"),
    ),
    (
        "returned-record-storage.mjs",
        "js",
        "returned-record-storage",
        include_str!("../web/returned-record-storage.mjs"),
    ),
    (
        "owner-namespace.mjs",
        "js",
        "owner-namespace",
        include_str!("../web/owner-namespace.mjs"),
    ),
    (
        "format-scalars.mjs",
        "js",
        "format-scalars",
        include_str!("../web/format-scalars.mjs"),
    ),
    (
        "worker-runtime.mjs",
        "js",
        "worker-runtime",
        include_str!("../web/worker-runtime.mjs"),
    ),
    (
        "scalar-worker.mjs",
        "workers",
        "scalar-worker",
        include_str!("../web/scalar-worker.mjs"),
    ),
];

/// ABI versions the dist loader and Worker implement; the manifest's `package.abi_version` must be one of them.
pub const LOADER_ABI_VERSIONS: [&str; 2] = ["scalar-wasm-0", "resource-wasm-0"];
const ALLOWED_CUSTOM_SECTIONS: [&str; 3] = ["khan.abi", "name", "target_features"];
pub const MEMORY_PROFILE: &str = "wasm32-web-default";

/// One compiled module of a package: its feature set, bytes and the ABI sidecar object the compiler produced.
pub struct DistModule {
    pub feature_set: FeatureSet,
    pub bytes: Vec<u8>,
    pub abi: Value,
}

/// One WGSL kernel of the `gpu` section: the shader and reflection bytes the GPU emitter produced, the row facts the
/// manifest repeats (the loader cross-checks them against the reflection) and an optional Wasm fallback entry point.
pub struct DistShader {
    pub entry: String,
    pub wgsl: Vec<u8>,
    pub reflection: Vec<u8>,
    pub workgroup_size: [u32; 3],
    pub bindings: usize,
    pub fallback_entry: Option<String>,
}

pub struct DistRequest<'a> {
    pub name: &'a str,
    pub modules: Vec<DistModule>,
    pub shaders: Vec<DistShader>,
    pub clang_version: String,
}

struct Emitted {
    path: String,
    sha256: String,
    size: usize,
}

struct Emitter {
    files: BTreeMap<String, Vec<u8>>,
    done: BTreeMap<&'static str, Emitted>,
    visiting: BTreeSet<&'static str>,
}

fn source(
    name: &str,
) -> Result<&'static (&'static str, &'static str, &'static str, &'static str), String> {
    SOURCES
        .iter()
        .find(|entry| entry.0 == name)
        .ok_or_else(|| format!("WD001: runtime asset {name} is not embedded in the compiler"))
}

/// Relative module specifiers (`'./name'`) that follow `from`, `import` or `import(`.
fn specifiers(text: &str) -> Vec<(usize, usize, String)> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &text[at..];
        let keyword = if rest.starts_with("from") {
            4
        } else if rest.starts_with("import") {
            6
        } else {
            at += 1;
            continue;
        };
        if at > 0
            && (bytes[at - 1].is_ascii_alphanumeric()
                || bytes[at - 1] == b'_'
                || bytes[at - 1] == b'.')
        {
            at += keyword;
            continue;
        }
        let mut cursor = at + keyword;
        while cursor < bytes.len() && (bytes[cursor] == b' ' || bytes[cursor] == b'\n') {
            cursor += 1;
        }
        if cursor < bytes.len() && bytes[cursor] == b'(' {
            cursor += 1;
            while cursor < bytes.len() && bytes[cursor] == b' ' {
                cursor += 1;
            }
        }
        if cursor + 2 < bytes.len()
            && (bytes[cursor] == b'\'' || bytes[cursor] == b'"')
            && bytes[cursor + 1] == b'.'
            && bytes[cursor + 2] == b'/'
        {
            let quote = bytes[cursor];
            let start = cursor + 1;
            if let Some(length) = bytes[start..].iter().position(|b| *b == quote) {
                found.push((
                    start,
                    start + length,
                    text[start..start + length].to_owned(),
                ));
                cursor = start + length;
            }
        }
        at = cursor.max(at + keyword);
    }
    found
}

fn relative(from_directory: &str, to: &str) -> String {
    let (target_directory, file) = to.split_once('/').unwrap_or(("", to));
    if target_directory == from_directory {
        format!("./{file}")
    } else {
        format!("../{target_directory}/{file}")
    }
}

impl Emitter {
    /// Emit `name` after its dependencies so every specifier can carry the dependency's content hash.
    fn emit(&mut self, name: &'static str) -> Result<String, String> {
        if let Some(done) = self.done.get(name) {
            return Ok(done.path.clone());
        }
        if !self.visiting.insert(name) {
            return Err(format!("WD002: cyclic runtime import through {name}"));
        }
        let (file, directory, stem, text) = source(name)?;
        let mut rewritten = String::with_capacity(text.len());
        let mut copied = 0;
        for (start, end, specifier) in specifiers(text) {
            let dependency = specifier.trim_start_matches("./");
            let dependency_name: &'static str = source(dependency)
                .map_err(|_| {
                    format!(
                        "WD001: {file} imports {specifier}, which the dist table does not embed"
                    )
                })?
                .0;
            let path = self.emit(dependency_name)?;
            rewritten.push_str(&text[copied..start]);
            rewritten.push_str(&relative(directory, &path));
            copied = end;
        }
        rewritten.push_str(&text[copied..]);
        let sha256 = sha256_hex(rewritten.as_bytes());
        let extension = file.rsplit('.').next().unwrap_or("mjs");
        let path = format!("{directory}/{stem}.{}.{extension}", &sha256[..12]);
        self.files
            .insert(path.clone(), rewritten.clone().into_bytes());
        self.done.insert(
            name,
            Emitted {
                path: path.clone(),
                sha256,
                size: rewritten.len(),
            },
        );
        self.visiting.remove(name);
        Ok(path)
    }
}

fn media(role: &str) -> &'static str {
    match role {
        "wasm" => "application/wasm",
        "data" | "reflection" => "application/json",
        "wgsl" => "text/wgsl",
        _ => "text/javascript",
    }
}

fn custom_section_names(inspection: &Inspection) -> Vec<&str> {
    inspection
        .custom_sections
        .iter()
        .map(String::as_str)
        .collect()
}

fn valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && name.len() <= 64
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Write the web-dist into `out`, which must not exist. The directory appears only when complete.
pub fn write_web_dist(out: &Path, request: &DistRequest) -> Result<PathBuf, String> {
    if !valid_name(request.name) {
        return Err(format!(
            "WD003: package name {:?} must match [A-Za-z][A-Za-z0-9_-]{{0,63}}",
            request.name
        ));
    }
    if out.symlink_metadata().is_ok() {
        return Err(
            "WD004: web-dist output must be a new directory; refusing to replace an existing path"
                .into(),
        );
    }
    let first = request
        .modules
        .first()
        .ok_or("WD005: a web-dist needs at least one module")?;
    let abi_version = first.abi["abi_version"]
        .as_str()
        .ok_or("WD005: ABI record has no abi_version")?
        .to_owned();
    let abi_schema = first.abi["schema_version"]
        .as_u64()
        .ok_or("WD005: ABI record has no schema_version")?;
    if !LOADER_ABI_VERSIONS.contains(&abi_version.as_str()) || abi_schema != 1 {
        return Err(format!(
            "WD006: the web-dist loader implements ABI {LOADER_ABI_VERSIONS:?} (schema 1), not {abi_version}"
        ));
    }

    let mut emitter = Emitter {
        files: BTreeMap::new(),
        done: BTreeMap::new(),
        visiting: BTreeSet::new(),
    };
    let loader = emitter.emit("web-loader.mjs")?;
    let worker = emitter.emit("scalar-worker.mjs")?;

    let mut file_rows: Vec<Value> = Vec::new();
    for (name, emitted) in &emitter.done {
        let role = match *name {
            "web-loader.mjs" => "loader",
            "scalar-worker.mjs" => "worker",
            other if other.ends_with(".json") => "data",
            _ => "module",
        };
        let mut row = json!({"path": emitted.path, "sha256": emitted.sha256, "size": emitted.size, "media_type": media(role), "role": role});
        if role == "loader" || role == "worker" {
            row["abi_versions"] = json!(LOADER_ABI_VERSIONS);
        }
        file_rows.push(row);
    }

    let mut modules = Vec::new();
    let mut features = Vec::new();
    let mut files_binary: Vec<(String, Vec<u8>)> = Vec::new();
    let mut ceilings: Option<(u64, Value)> = None;
    let mut granted: Option<Vec<&'static str>> = None;
    for module in &request.modules {
        let inspection = verify_module(&module.bytes, module.feature_set)?;
        let disallowed: Vec<&str> = custom_section_names(&inspection)
            .into_iter()
            .filter(|s| !ALLOWED_CUSTOM_SECTIONS.contains(s))
            .collect();
        if !disallowed.is_empty() {
            return Err(format!(
                "WD007: custom sections outside the allowlist: {}",
                disallowed.join(", ")
            ));
        }
        let memory = inspection
            .memories
            .first()
            .ok_or("WD008: module declares no memory")?;
        let maximum = memory
            .maximum
            .ok_or("WD008: module memory has no maximum")?;
        let ceiling = maximum * 65536;
        if inspection.memories.len() != 1 || memory.memory64 {
            return Err("WD008: exactly one 32-bit memory is required".into());
        }
        let digest = sha256_hex(&module.bytes);
        let set = module.feature_set.name();
        let path = format!("wasm/{}.{set}.{}.wasm", request.name, &digest[..12]);
        file_rows.push(json!({"path": path, "sha256": digest, "size": module.bytes.len(), "media_type": "application/wasm", "role": "wasm"}));
        files_binary.push((path.clone(), module.bytes.clone()));
        let mut abi = module.abi.clone();
        abi["module"] = json!({"path": format!("{}.{set}.{}.wasm", request.name, &digest[..12]), "sha256": digest});
        let this_ceiling = abi["max_memory_bytes"]
            .as_u64()
            .ok_or("WD005: ABI record has no max_memory_bytes")?;
        if this_ceiling != ceiling {
            return Err(format!(
                "WD008: module {set} declares a {ceiling}-byte memory maximum but its ABI record says {this_ceiling}"
            ));
        }
        // Consolidated release gate: the pinned profile contract (exports, imports, memory, sections) of this module.
        release_scan(
            &module.bytes,
            &abi,
            &ScanOptions {
                release: true,
                host_paths: Vec::new(),
            },
        )?;
        ceilings = Some((ceiling, abi.clone()));
        // Authorities follow the module's real imports (default-deny): print needs output.print, any other env import
        // needs resource.host-buffers; the shared memory import of a threads module is not an authority.
        let mut need: BTreeSet<&'static str> = BTreeSet::new();
        for (import_module, import_name, kind) in &inspection.imports {
            let shared_memory = *kind == 2
                && import_module == "env"
                && import_name == "memory"
                && module.feature_set == FeatureSet::Threads;
            if !shared_memory && (import_module != "env" || *kind != 0) {
                return Err(format!(
                    "WD009: import {import_module}.{import_name} is outside the khan-env-abi-v1 world"
                ));
            }
            if shared_memory || import_name == "khan_fail" {
                continue;
            }
            need.insert(if import_name.starts_with("khan_print_") {
                "output.print"
            } else {
                "resource.host-buffers"
            });
        }
        let need: Vec<&'static str> = need.into_iter().collect();
        if let Some(previous) = &granted
            && *previous != need
        {
            return Err("WD009: feature sets of one package need different authorities".into());
        }
        granted = Some(need);
        features.push(json!({"feature_set": set, "requires": module.feature_set.requires(), "observed_features": inspection.features, "module": path}));
        modules.push(json!({"feature_set": set, "file": path, "abi": abi}));
    }
    let (ceiling, sample_abi) = ceilings.ok_or("WD005: no module")?;
    let functions = sample_abi["functions"]
        .as_object()
        .ok_or("WD005: ABI record has no functions")?;
    let entry_points: Vec<Value> = functions
        .iter()
        .map(|(name, function)| json!({"name": name, "export": function["export"], "inputs": function["inputs"], "outputs": function["outputs"], "callable": function["callable"]}))
        .collect();

    let mut shader_rows: Vec<Value> = Vec::new();
    let mut shader_entries: BTreeSet<&str> = BTreeSet::new();
    for shader in &request.shaders {
        if !valid_name(&shader.entry) || !shader_entries.insert(&shader.entry) {
            return Err(format!(
                "WD011: shader entry {:?} must be a unique [A-Za-z][A-Za-z0-9_-]{{0,63}} name",
                shader.entry
            ));
        }
        if shader.wgsl.is_empty()
            || shader.reflection.is_empty()
            || shader.wgsl.len() > 1_048_576
            || shader.reflection.len() > 1_048_576
        {
            return Err(format!(
                "WD011: shader {} has an empty or oversized asset",
                shader.entry
            ));
        }
        if let Some(fallback) = &shader.fallback_entry
            && !entry_points
                .iter()
                .any(|entry| entry["name"] == fallback.as_str())
        {
            return Err(format!(
                "WD012: shader {} names fallback entry {fallback:?}, which is not an entry point of the Wasm module",
                shader.entry
            ));
        }
        let wgsl_digest = sha256_hex(&shader.wgsl);
        let reflection_digest = sha256_hex(&shader.reflection);
        let wgsl_path = format!("wgsl/{}.{}.wgsl", shader.entry, &wgsl_digest[..12]);
        let reflection_path = format!(
            "reflection/{}.{}.json",
            shader.entry,
            &reflection_digest[..12]
        );
        file_rows.push(json!({"path": wgsl_path, "sha256": wgsl_digest, "size": shader.wgsl.len(), "media_type": "text/wgsl", "role": "wgsl", "entry": shader.entry}));
        file_rows.push(json!({"path": reflection_path, "sha256": reflection_digest, "size": shader.reflection.len(), "media_type": "application/json", "role": "reflection", "entry": shader.entry}));
        files_binary.push((wgsl_path.clone(), shader.wgsl.clone()));
        files_binary.push((reflection_path.clone(), shader.reflection.clone()));
        shader_rows.push(json!({
            "entry": shader.entry, "wgsl": wgsl_path, "reflection": reflection_path,
            "workgroup_size": shader.workgroup_size, "bindings": shader.bindings,
            "fallback_entry": shader.fallback_entry,
        }));
    }

    file_rows.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    let build_lines: String = file_rows
        .iter()
        .map(|row| {
            format!(
                "{}\0{}\n",
                row["path"].as_str().unwrap_or(""),
                row["sha256"].as_str().unwrap_or("")
            )
        })
        .collect();
    let build_id = sha256_hex(build_lines.as_bytes());

    let preference: Vec<&str> = [FeatureSet::Threads, FeatureSet::Simd128, FeatureSet::Mvp]
        .into_iter()
        .filter(|set| {
            request
                .modules
                .iter()
                .any(|module| module.feature_set == *set)
        })
        .map(FeatureSet::name)
        .collect();
    let fallback_entries: Vec<Value> = preference
        .windows(2)
        .map(|pair| json!({"from": pair[0], "to": pair[1], "reason_code": "F-REQUIRES-MISSING", "semantic_equivalence": "identical-results"}))
        .collect();
    let has_threads = request
        .modules
        .iter()
        .any(|module| module.feature_set == FeatureSet::Threads);
    // ADR-K025: a package that already needs cross-origin isolation for its threads module also offers the shared-memory
    // scheduler. Every fallback is listed only for the structured task kinds whose results are identical in both modes.
    let kinds = json!(["parallel-map", "ordered-reduce"]);
    let worker_failure = json!(["worker-create-failed", "worker-csp-denied"]);
    let mut scheduler_modes = vec![
        json!({"name": "main-realm", "requires": []}),
        json!({"name": "dedicated-worker", "requires": ["worker"]}),
    ];
    let mut scheduler_fallbacks = Vec::new();
    if has_threads {
        scheduler_modes.push(
            json!({"name": "shared-memory-workers", "requires": ["worker", "shared-memory"]}),
        );
        scheduler_fallbacks.push(json!({"from": "shared-memory-workers", "to": "dedicated-worker", "reasons": ["not-cross-origin-isolated", "shared-memory-unavailable"], "equivalent_for": kinds}));
        scheduler_fallbacks.push(json!({"from": "shared-memory-workers", "to": "main-realm", "reasons": worker_failure, "equivalent_for": kinds}));
    }
    scheduler_fallbacks.push(json!({"from": "dedicated-worker", "to": "main-realm", "reasons": worker_failure, "equivalent_for": kinds}));
    let cap = |key: &str| sample_abi.get(key).cloned().unwrap_or(Value::Null);

    let manifest = json!({
        "schema_version": 1,
        "kind": "khan-web-manifest",
        "experimental": true,
        "profile": "release",
        "build": {
            "build_id": build_id,
            "compiler": {"name": "khan", "version": env!("CARGO_PKG_VERSION"), "target": "wasm32-web"},
            "toolchain": {"clang": request.clang_version},
        },
        "files": file_rows,
        "package": {
            "name": request.name,
            "world": "khan-env-abi-v1",
            "abi_version": abi_version,
            "abi_schema_version": abi_schema,
            "entry_points": entry_points,
            "modules": modules,
            "loader": loader,
            "workers": [{"name": "scalar", "file": worker}],
        },
        "features": {"baseline": "mvp", "entries": features},
        "fallbacks": {"terminal": "mvp", "preference": preference, "entries": fallback_entries, "implementations": []},
        "scheduler": {
            "modes": scheduler_modes,
            "default": "dedicated-worker",
            "fallbacks": scheduler_fallbacks,
            "isolation": if has_threads { json!({"coop": "same-origin", "coep": "require-corp"}) } else { Value::Null },
            "shared_memory_scheduler": has_threads,
        },
        "authorities": {"target": if shader_rows.is_empty() { "cpu-only" } else { "webgpu" }, "granted": granted.unwrap_or_default(), "approved_imports": []},
        "resources": {
            "memory": {"profiles": [{"id": MEMORY_PROFILE, "max_memory_bytes": ceiling}], "default_profile": MEMORY_PROFILE},
            "resource_ceilings": {"max_resource_bytes": cap("max_resource_bytes"), "max_resource_handles": cap("max_resource_handles"), "max_output_bytes": cap("max_output_bytes")},
            "host_limits": Value::Null,
        },
        "custom_sections": {"allowlist": ALLOWED_CUSTOM_SECTIONS},
        "gpu": if shader_rows.is_empty() { Value::Null } else { json!({"shaders": shader_rows}) },
    });
    check_manifest_pins(&manifest)?;
    let text = serde_json::to_string_pretty(&manifest).map_err(|e| e.to_string())?;
    if text.len() > 1_048_576 {
        return Err("B003: web package manifest byte budget exceeded".into());
    }

    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let stage = parent.join(format!(".khan-dist-{}-{nonce}", std::process::id()));
    let result = (|| -> Result<(), String> {
        for (path, bytes) in emitter
            .files
            .iter()
            .chain(files_binary.iter().map(|(p, b)| (p, b)))
        {
            let target = stage.join(path);
            fs::create_dir_all(target.parent().ok_or("WD010: bad asset path")?)
                .map_err(|e| e.to_string())?;
            fs::write(&target, bytes).map_err(|e| e.to_string())?;
        }
        fs::write(stage.join("khan.web.json"), format!("{text}\n")).map_err(|e| e.to_string())?;
        fs::rename(&stage, out).map_err(|e| format!("cannot install {}: {e}", out.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result.map(|()| out.to_path_buf())
}

fn sorted_keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value
        .as_object()
        .map(|object| object.keys().cloned().collect())
        .unwrap_or_default();
    keys.sort();
    keys
}

fn pinned_strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Check a `khan.web.json` against the pinned web-dist contract (`web_dist` in `web/abi/wasm-profile-pins.json`): the exact key
/// sets of every section, the authority vocabulary (default-deny, no approved host imports in a Khan-produced dist), the GPU
/// section shape and the custom-section allowlist. `write_web_dist` runs it on every manifest it produces, so the producer cannot
/// drift from the pin; a host package (`khan-web-host-v1`) is a separate contract pinned under `host_registry`.
pub fn check_manifest_pins(manifest: &Value) -> Result<(), String> {
    let pins = &crate::wasm_features::profile_pins()["web_dist"];
    let fail = |what: String| {
        Err(format!(
            "WD020: web-dist manifest differs from its pinned contract: {what}"
        ))
    };
    let shape = &pins["manifest"];
    for (field, expected) in [
        ("schema_version", &shape["schema_version"]),
        ("kind", &shape["kind"]),
        ("profile", &shape["profile"]),
    ] {
        if manifest[field] != *expected {
            return fail(format!(
                "{field} is {} (pinned {expected})",
                manifest[field]
            ));
        }
    }
    if manifest["package"]["world"] != shape["world"] {
        return fail("package.world".into());
    }
    let mut expected_top = pinned_strings(&shape["top_level_keys"]);
    expected_top.sort();
    if sorted_keys(manifest) != expected_top {
        return fail(format!("top-level keys {:?}", sorted_keys(manifest)));
    }
    for (section, pinned) in [
        ("build", "build_keys"),
        ("package", "package_keys"),
        ("features", "features_keys"),
        ("fallbacks", "fallbacks_keys"),
        ("scheduler", "scheduler_keys"),
        ("resources", "resources_keys"),
    ] {
        let mut expected = pinned_strings(&shape[pinned]);
        expected.sort();
        if sorted_keys(&manifest[section]) != expected {
            return fail(format!(
                "{section} keys {:?}",
                sorted_keys(&manifest[section])
            ));
        }
    }
    let authorities = &pins["authorities"];
    let mut expected = pinned_strings(&authorities["keys"]);
    expected.sort();
    if sorted_keys(&manifest["authorities"]) != expected {
        return fail("authorities keys".into());
    }
    let target = manifest["authorities"]["target"].as_str().unwrap_or("");
    if !pinned_strings(&authorities["targets"])
        .iter()
        .any(|t| t == target)
    {
        return fail(format!("authorities.target {target:?}"));
    }
    if (target == "webgpu") != !manifest["gpu"].is_null() {
        return fail("authorities.target and the gpu section disagree".into());
    }
    let vocabulary = pinned_strings(&authorities["granted_vocabulary"]);
    for granted in manifest["authorities"]["granted"]
        .as_array()
        .into_iter()
        .flatten()
    {
        if !granted
            .as_str()
            .is_some_and(|g| vocabulary.iter().any(|v| v == g))
        {
            return fail(format!(
                "authority {granted} is outside the pinned vocabulary"
            ));
        }
    }
    if manifest["authorities"]["approved_imports"] != json!([]) {
        return fail("a Khan-produced web-dist approves no host imports".into());
    }
    let gpu = &pins["gpu"];
    if !manifest["gpu"].is_null() {
        let mut expected = pinned_strings(&gpu["keys"]);
        expected.sort();
        if sorted_keys(&manifest["gpu"]) != expected {
            return fail("gpu keys".into());
        }
        let mut expected_shader = pinned_strings(&gpu["shader_keys"]);
        expected_shader.sort();
        for shader in manifest["gpu"]["shaders"].as_array().into_iter().flatten() {
            if sorted_keys(shader) != expected_shader {
                return fail(format!("gpu shader keys {:?}", sorted_keys(shader)));
            }
            if shader["workgroup_size"].as_array().map(Vec::len) != Some(3) {
                return fail("gpu shader workgroup_size".into());
            }
        }
    }
    if pinned_strings(&pins["custom_sections"]["allowlist"])
        != pinned_strings(&manifest["custom_sections"]["allowlist"])
    {
        return fail("custom-section allowlist".into());
    }
    for file in manifest["files"].as_array().into_iter().flatten() {
        let role = file["role"].as_str().unwrap_or("");
        if shape["file_roles"][role] != file["media_type"] {
            return fail(format!(
                "file role {role:?} with media type {}",
                file["media_type"]
            ));
        }
    }
    Ok(())
}
