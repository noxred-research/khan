use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn command(args: &[String]) -> Result<(), String> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        supported(args)
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = args;
        Err("MX601: isolated macro CLI requires Linux/glibc; no unconfined fallback".into())
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn supported(args: &[String]) -> Result<(), String> {
    use khan::macros::host::{IsolatedExpander, SandboxLimits, capture_input};
    use khan::macros::{ExpandRequest, InputKind, compile_expansion};
    let input = Path::new(args.first().ok_or("expand requires a source file")?);
    let mut output = None;
    let mut review_path = None;
    let mut input_root = None;
    let mut declarations = Vec::new();
    let mut seed = None;
    let mut profile = khan::check::LanguageProfile::Legacy;
    let mut profile_given = false;
    let mut check = false;
    let mut run = false;
    let mut index = 1;
    while index < args.len() {
        let flag = args[index].as_str();
        if matches!(flag, "--check" | "--run") {
            let selected = if flag == "--check" {
                &mut check
            } else {
                &mut run
            };
            if *selected {
                return Err(format!("duplicate {flag}"));
            }
            *selected = true;
        } else {
            index += 1;
            let value = args
                .get(index)
                .ok_or_else(|| format!("missing {flag} value"))?;
            match flag {
                "-o" if output.is_none() => output = Some(PathBuf::from(value)),
                "--review" if review_path.is_none() => review_path = Some(PathBuf::from(value)),
                "--input-root" if input_root.is_none() => input_root = Some(PathBuf::from(value)),
                "--input" => {
                    if declarations.len() >= khan::macros::expand::MAX_INPUTS {
                        return Err("too many declared macro inputs".into());
                    }
                    let parts = value.splitn(4, ':').collect::<Vec<_>>();
                    if parts.len() != 4 {
                        return Err(
                            "--input requires NAME:tokens|octets:SHA256:RELATIVE_PATH".into()
                        );
                    }
                    let kind = match parts[1] {
                        "tokens" => InputKind::Tokens,
                        "octets" => InputKind::Octets,
                        _ => return Err("unknown macro input kind".into()),
                    };
                    declarations.push((
                        parts[0].to_owned(),
                        kind,
                        parts[2].to_owned(),
                        parts[3].to_owned(),
                    ));
                }
                "--seed" if seed.is_none() => {
                    seed = Some(value.parse::<u64>().map_err(|_| "--seed requires u64")?)
                }
                "--language-profile" if !profile_given => {
                    profile = super::parse_language_profile(value)?;
                    profile_given = true;
                }
                _ => return Err(format!("unsupported or duplicate expand option {flag}")),
            }
        }
        index += 1;
    }
    let out = output.ok_or("expand requires -o <new-expanded-source.kh>")?;
    if out.extension().and_then(|s| s.to_str()) != Some("kh") {
        return Err("expanded source requires .kh extension".into());
    }
    let review_path = review_path
        .ok_or("expand requires an independently supplied --review identity descriptor")?;
    if input_root.is_some() != !declarations.is_empty() {
        return Err(
            "--input-root is required exactly when declared --input grants are supplied".into(),
        );
    }
    let review = parse_review(&super::read_text(&review_path, 65_536)?)?;
    let compiler = std::env::current_exe().map_err(|e| e.to_string())?;
    let compiler_sha256 = super::hash_artifact(&compiler)?;
    if compiler_sha256 != review.2 {
        return Err("MX602: supplied compiler identity does not match this CLI".into());
    }
    let source = super::read_text(input, khan::Limits::default().max_source_bytes)?;
    let source_id = input
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("source basename must be UTF-8")?;
    let mut request = ExpandRequest::new(source_id, &source, &compiler_sha256);
    request.profile = profile;
    request.seed = seed;
    let mut input_names = BTreeSet::new();
    // The CLI acquires at most 32 MiB of declared file contents. The canonical
    // request has its own independent 64 MiB ceiling in the macro producer.
    let mut input_bytes = 0usize;
    for (name, kind, sha256, relative) in declarations {
        if !input_names.insert(name.clone()) {
            return Err("duplicate declared macro input".into());
        }
        let remaining = (32 * 1024 * 1024usize).saturating_sub(input_bytes);
        let captured = capture_input(
            input_root.as_deref().expect("validated input root"),
            &relative,
            &name,
            kind,
            &sha256,
            remaining.min(khan::macros::expand::MAX_INPUT_BYTES),
        )
        .map_err(|e| e.to_string())?;
        input_bytes += captured.bytes.len();
        request.inputs.push(captured);
    }
    request.inputs.sort_by(|a, b| a.name.cmp(&b.name));
    request.validate().map_err(|e| e.to_string())?;
    let map_path = out.with_extension("macro.map.bin");
    let request_path = out.with_extension("macro.request.bin");
    let manifest_path = out.with_extension("macro.manifest.txt");
    let receipt_path = out.with_extension("macro.json");
    let destinations = [
        &out,
        &map_path,
        &request_path,
        &manifest_path,
        &receipt_path,
    ];
    for (position, destination) in destinations.iter().enumerate() {
        for protected in [input, review_path.as_path()] {
            super::protect_source(protected, destination)?;
        }
        for other in &destinations[..position] {
            super::protect_artifact_pair(other, destination)?;
        }
        if fs::symlink_metadata(destination).is_ok() {
            return Err(format!(
                "macro output must be new: {}",
                destination.display()
            ));
        }
    }
    let expander = IsolatedExpander::new(review.0, review.1, SandboxLimits::default())
        .map_err(|e| e.to_string())?;
    let expansion = expander.expand(&request).map_err(|e| e.to_string())?;
    let program = if check || run {
        Some(compile_expansion(&expansion, &request).map_err(|d| {
            format!(
                "{}:{}..{}: {}: {}",
                d.source_id, d.span.start, d.span.end, d.code, d.message
            )
        })?)
    } else {
        None
    };
    if super::read_text(input, request.limits.frontend.max_source_bytes)? != source
        || super::hash_artifact(&compiler)? != compiler_sha256
    {
        return Err("MX602: source or compiler changed during macro processing".into());
    }
    let bundle = expansion
        .source_bundle(&request)
        .map_err(|e| e.to_string())?;
    let map = bundle.span_map_bytes();
    let encoded_request = bundle.request_bytes();
    let manifest = bundle.manifest_text();
    let identity = expansion.manifest();
    let receipt = serde_json::json!({"schema_version":1,"kind":"khan-private-macro-source-bundle","generator":identity.generator,
        "compiler_sha256":compiler_sha256,"source_sha256":identity.source_sha256,"expanded_sha256":identity.expanded_sha256,
        "span_map_sha256":identity.map_sha256,"request_sha256":identity.request_sha256,"manifest_sha256":khan::digest::sha256_hex(manifest.as_bytes()),
        "derived_source_bundle_sha256":bundle.sha256(),"compiler_witness":"expanded-source-only; bundle captures original derivation",
        "source":out.file_name().and_then(|s| s.to_str()),"span_map":map_path.file_name().and_then(|s| s.to_str()),
        "request":request_path.file_name().and_then(|s| s.to_str()),"manifest":manifest_path.file_name().and_then(|s| s.to_str()),
        "compiler_checked":program.is_some(),"publication_authorized":false,"qualification":"experimental"});
    let receipt_bytes = serde_json::to_vec_pretty(&receipt).map_err(|e| e.to_string())?;
    for (path, bytes) in [
        (&out, bundle.expanded().as_bytes()),
        (&map_path, map),
        (&request_path, encoded_request),
        (&manifest_path, manifest.as_bytes()),
        (&receipt_path, receipt_bytes.as_slice()),
    ] {
        super::write_private_debug_output(path, bytes)?;
    }
    if run {
        khan::eval::execute_with_writer(
            program.as_ref().expect("run compiled the expansion"),
            "main",
            Vec::new(),
            &Default::default(),
            &mut std::io::stdout().lock(),
        )
        .map_err(|d| {
            let mapped = expansion.map_diagnostic(&d);
            format!(
                "{}:{}..{}: {}: {}",
                mapped.source_id, mapped.span.start, mapped.span.end, mapped.code, mapped.message
            )
        })?;
    } else {
        println!(
            "expanded private source {} (publication disabled)",
            out.display()
        );
    }
    Ok(())
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub(crate) fn parse_review(
    text: &str,
) -> Result<
    (
        khan::macros::host::ReviewedBinary,
        khan::macros::host::WorkerReview,
        String,
    ),
    String,
> {
    use khan::macros::host::{ReviewedBinary, WorkerReview};
    fn object<'a>(
        value: &'a serde_json::Value,
        fields: &[&str],
    ) -> Result<&'a serde_json::Map<String, serde_json::Value>, String> {
        let map = value.as_object().ok_or("macro review object required")?;
        if map.len() != fields.len() || fields.iter().any(|key| !map.contains_key(*key)) {
            return Err("unknown or missing macro review fields".into());
        }
        Ok(map)
    }
    fn string<'a>(
        map: &'a serde_json::Map<String, serde_json::Value>,
        key: &str,
    ) -> Result<&'a str, String> {
        map[key]
            .as_str()
            .ok_or_else(|| format!("macro review {key} must be string"))
    }
    fn binary(value: &serde_json::Value) -> Result<ReviewedBinary, String> {
        let map = object(value, &["path", "sha256"])?;
        let path = PathBuf::from(string(map, "path")?);
        if !path.is_absolute() {
            return Err("reviewed binary paths must be absolute".into());
        }
        Ok(ReviewedBinary {
            path,
            sha256: string(map, "sha256")?.to_owned(),
        })
    }
    let value = khan::protocol::parse_json(text.as_bytes(), 8, 4096).map_err(|e| e.to_string())?;
    let root = object(
        &value,
        &[
            "schema_version",
            "kind",
            "compiler_sha256",
            "bwrap",
            "worker",
        ],
    )?;
    if root["schema_version"] != 1 || root["kind"] != "khan-macro-review-input" {
        return Err("unsupported macro review identity descriptor".into());
    }
    let worker = object(&root["worker"], &["binary", "dependencies"])?;
    let dependencies = worker["dependencies"]
        .as_array()
        .ok_or("reviewed dependencies array required")?;
    if dependencies.len() > 32 {
        return Err("reviewed dependency count exceeds limit".into());
    }
    let mut entries = Vec::new();
    let mut names = BTreeSet::new();
    for dependency in dependencies {
        let item = object(dependency, &["path", "sha256"])?;
        let name = string(item, "path")?.to_owned();
        if !names.insert(name.clone()) {
            return Err("duplicate reviewed dependency".into());
        }
        entries.push((name, string(item, "sha256")?.to_owned()));
    }
    entries.sort();
    Ok((
        binary(&root["bwrap"])?,
        WorkerReview {
            binary: binary(&worker["binary"])?,
            dependencies: entries,
        },
        string(root, "compiler_sha256")?.to_owned(),
    ))
}

pub(crate) fn identity(args: &[String]) -> Result<(), String> {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use khan::macros::host::{inspect_binary, inspect_worker};
        let worker_path = Path::new(
            args.first()
                .ok_or("macro-identity requires a worker executable")?,
        );
        let mut bwrap_path = PathBuf::from("/usr/bin/bwrap");
        let mut bwrap_given = false;
        let mut output = None;
        let mut index = 1;
        while index < args.len() {
            let flag = args[index].as_str();
            index += 1;
            let value = args
                .get(index)
                .ok_or_else(|| format!("missing {flag} value"))?;
            match flag {
                "--bwrap" if !bwrap_given => {
                    bwrap_path = PathBuf::from(value);
                    bwrap_given = true;
                }
                "-o" if output.is_none() => output = Some(PathBuf::from(value)),
                _ => {
                    return Err(format!(
                        "unsupported or duplicate macro-identity option {flag}"
                    ));
                }
            }
            index += 1;
        }
        let out = output.ok_or("macro-identity requires -o <new-identity.json>")?;
        let worker_path = fs::canonicalize(worker_path).map_err(|e| e.to_string())?;
        let bwrap_path = fs::canonicalize(bwrap_path).map_err(|e| e.to_string())?;
        let compiler = std::env::current_exe().map_err(|e| e.to_string())?;
        for path in [&worker_path, &bwrap_path, &compiler] {
            super::protect_source(path, &out)?;
        }
        let worker = inspect_worker(&worker_path).map_err(|e| e.to_string())?;
        let bwrap = inspect_binary(&bwrap_path).map_err(|e| e.to_string())?;
        let value = serde_json::json!({"schema_version":1,"kind":"khan-macro-review-input",
            "compiler_sha256":super::hash_artifact(&compiler)?,
            "bwrap":{"path":bwrap.path,"sha256":bwrap.sha256},
            "worker":{"binary":{"path":worker.binary.path,"sha256":worker.binary.sha256},
                "dependencies":worker.dependencies.iter().map(|(path,sha256)|serde_json::json!({"path":path,"sha256":sha256})).collect::<Vec<_>>()}});
        let bytes = serde_json::to_vec_pretty(&value).map_err(|e| e.to_string())?;
        super::write_private_debug_output(&out, &bytes)?;
        println!(
            "captured private macro identity inputs {}; not review or publication approval",
            out.display()
        );
        Ok(())
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = args;
        Err("MX601: macro worker identity inspection requires Linux/glibc".into())
    }
}
