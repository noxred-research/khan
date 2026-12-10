use khan_common_vm::*;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "khan-common-vm-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn successful(output: Output) -> Output {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn decode(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

fn generate(directory: &Path, check: bool) -> Output {
    let mut command = Command::new("python3");
    command
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("generate.py"))
        .arg("--output")
        .arg(directory)
        .env("PYTHONDONTWRITEBYTECODE", "1");
    if check {
        command.arg("--check");
    }
    command.output().unwrap()
}

#[test]
fn generator_detects_drift_and_fresh_outputs_execute_against_cpu() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    successful(generate(&root.join("generated"), true));
    let scratch = Scratch::new();
    let generated = scratch.0.join("generated");
    successful(generate(&generated, false));
    successful(generate(&generated, true));
    fs::write(generated.join("malformed.json"), b"stale artifact\n").unwrap();
    let stale = generate(&generated, true);
    assert!(!stale.status.success());
    assert!(
        String::from_utf8_lossy(&stale.stderr).contains("generated source differs: malformed.json")
    );
    successful(generate(&generated, false));

    let corpus: Value =
        serde_json::from_slice(&fs::read(generated.join("malformed.json")).unwrap()).unwrap();
    let program = verify(
        &decode(corpus["good_image_hex"].as_str().unwrap()),
        TrustedDigest::from_trusted_source(
            decode(corpus["good_trusted_digest"].as_str().unwrap())
                .try_into()
                .unwrap(),
        ),
    )
    .unwrap();
    for fixture in corpus["fixtures"].as_array().unwrap() {
        let rejection = verify(
            &decode(fixture["image_hex"].as_str().unwrap()),
            TrustedDigest::from_trusted_source(
                decode(fixture["trusted_digest"].as_str().unwrap())
                    .try_into()
                    .unwrap(),
            ),
        )
        .unwrap_err();
        assert_eq!(rejection.class, fixture["class"].as_str().unwrap());
    }
    let request = json!({
        "verified": program.reference_view(),
        "launch": {"lanes": 1, "fuel": 4, "quantum": 4},
        "memory": {"read_only": [], "lane_partitioned": [], "atomic": []},
        "initial": null,
        "refills": [],
    });
    let mut cpu = CpuSession::new(
        program,
        LaunchDescriptor {
            lanes: 1,
            workgroup_size: 1,
            workgroups: [1, 1, 1],
            fuel: 4,
            quantum: 4,
            generation: 1,
        },
        GuestMemory::empty(),
        None,
    )
    .unwrap();
    assert_eq!(cpu.run().unwrap().status, RunStatus::Complete);
    assert_eq!(cpu.outputs().unwrap()[0].bits, 5);
    let mut reference = Command::new("python3")
        .arg(generated.join("reference.py"))
        .env("PYTHONPATH", root)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    reference
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&request).unwrap())
        .unwrap();
    let output = successful(reference.wait_with_output().unwrap());
    let observed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(observed, cpu.observation());
}

#[cfg(feature = "source")]
#[test]
fn source_cli_builds_runs_and_refuses_unsupported_or_untrusted_inputs() {
    let scratch = Scratch::new();
    let source = scratch.0.join("main.kh");
    let image = scratch.0.join("main.kvm");
    let binary = env!("CARGO_BIN_EXE_common-vm");
    fs::write(&source, "fn main()->i32{-2147483648i32}").unwrap();
    successful(
        Command::new(binary)
            .arg("build")
            .arg(&source)
            .args(["--target", "vm-cpu", "-o"])
            .arg(&image)
            .output()
            .unwrap(),
    );
    let digest = fs::read_to_string(scratch.0.join("main.kvm.trusted-sha256")).unwrap();
    let output = successful(
        Command::new(binary)
            .arg("run")
            .arg(&image)
            .args(["--trusted-sha256", digest.trim()])
            .output()
            .unwrap(),
    );
    let observed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(observed["status"], "Complete");
    assert_eq!(observed["outputs"], json!([0x80000000u32]));

    let mut damaged = fs::read(&image).unwrap();
    damaged[128] ^= 1;
    fs::write(&image, damaged).unwrap();
    let rejected = Command::new(binary)
        .arg("run")
        .arg(&image)
        .args(["--trusted-sha256", digest.trim()])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("trusted_digest"));

    for (text, error) in [
        ("fn main()->f32{2f32}", "unsupported_source"),
        ("fn main(x i32)->i32{x}", "CLI requires zero source inputs"),
    ] {
        fs::write(&source, text).unwrap();
        let refused = scratch.0.join("refused.kvm");
        let output = Command::new(binary)
            .arg("build")
            .arg(&source)
            .args(["--target", "vm-cpu", "-o"])
            .arg(&refused)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(error));
        assert!(!refused.exists());
        assert!(!scratch.0.join("refused.kvm.trusted-sha256").exists());
    }
}

#[cfg(feature = "source")]
fn refused_build(source: &Path, image: &Path) {
    let original = fs::read(source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_common-vm"))
        .arg("build")
        .arg(source)
        .args(["--target", "vm-cpu", "-o"])
        .arg(image)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "must not report partial success");
    assert!(!output.stderr.is_empty(), "must report the output failure");
    assert_eq!(fs::read(source).unwrap(), original);
}

#[cfg(feature = "source")]
#[test]
fn source_cli_never_overwrites_existing_image_or_sidecar() {
    for (existing_image, existing_sidecar) in [(true, false), (false, true), (true, true)] {
        let scratch = Scratch::new();
        let source = scratch.0.join("main.kh");
        let image = scratch.0.join("main.kvm");
        let sidecar = scratch.0.join("main.kvm.trusted-sha256");
        fs::write(&source, "fn main()->i32{5i32}").unwrap();
        if existing_image {
            fs::write(&image, b"preexisting image\n").unwrap();
        }
        if existing_sidecar {
            fs::write(&sidecar, b"preexisting sidecar\n").unwrap();
        }
        refused_build(&source, &image);
        if existing_image {
            assert_eq!(fs::read(&image).unwrap(), b"preexisting image\n");
        } else {
            #[cfg(unix)]
            assert!(!image.exists(), "sidecar refusal must roll back new image");
        }
        if existing_sidecar {
            assert_eq!(fs::read(&sidecar).unwrap(), b"preexisting sidecar\n");
        } else {
            assert!(!sidecar.exists());
        }
    }
}

#[cfg(feature = "source")]
#[test]
fn source_cli_refuses_source_output_and_source_sidecar_aliases() {
    let scratch = Scratch::new();
    let source = scratch.0.join("main.kh");
    fs::write(&source, "fn main()->i32{5i32}").unwrap();
    refused_build(&source, &source);
    assert!(!scratch.0.join("main.kh.trusted-sha256").exists());

    let image = scratch.0.join("main.kvm");
    let sidecar_source = scratch.0.join("main.kvm.trusted-sha256");
    fs::write(&sidecar_source, "fn main()->i32{5i32}").unwrap();
    refused_build(&sidecar_source, &image);
    #[cfg(unix)]
    assert!(!image.exists());

    let hardlink = scratch.0.join("source-hardlink.kvm");
    fs::hard_link(&source, &hardlink).unwrap();
    refused_build(&source, &hardlink);
    assert_eq!(fs::read(&hardlink).unwrap(), fs::read(&source).unwrap());
    assert!(
        !scratch
            .0
            .join("source-hardlink.kvm.trusted-sha256")
            .exists()
    );

    let image = scratch.0.join("sidecar-hardlink.kvm");
    let sidecar = scratch.0.join("sidecar-hardlink.kvm.trusted-sha256");
    fs::hard_link(&source, &sidecar).unwrap();
    refused_build(&source, &image);
    assert_eq!(fs::read(&sidecar).unwrap(), fs::read(&source).unwrap());
    #[cfg(unix)]
    assert!(!image.exists());
}

#[cfg(all(feature = "source", unix))]
#[test]
fn source_cli_refuses_symlink_outputs_without_touching_their_targets() {
    use std::os::unix::fs::symlink;

    for image_link in [true, false] {
        let scratch = Scratch::new();
        let source = scratch.0.join("main.kh");
        let image = scratch.0.join("main.kvm");
        let sidecar = scratch.0.join("main.kvm.trusted-sha256");
        fs::write(&source, "fn main()->i32{5i32}").unwrap();
        let link = if image_link { &image } else { &sidecar };
        symlink(&source, link).unwrap();
        refused_build(&source, &image);
        assert_eq!(fs::read_link(link).unwrap(), source);
        if image_link {
            assert!(!sidecar.exists());
        } else {
            assert!(!image.exists());
        }
    }

    for image_link in [true, false] {
        for dangling in [true, false] {
            let scratch = Scratch::new();
            let source = scratch.0.join("main.kh");
            let image = scratch.0.join("main.kvm");
            let sidecar = scratch.0.join("main.kvm.trusted-sha256");
            let target = scratch.0.join("target");
            fs::write(&source, "fn main()->i32{5i32}").unwrap();
            if !dangling {
                fs::write(&target, b"target must survive\n").unwrap();
            }
            let link = if image_link { &image } else { &sidecar };
            symlink(&target, link).unwrap();
            refused_build(&source, &image);
            assert_eq!(fs::read_link(link).unwrap(), target);
            if dangling {
                assert!(!target.exists());
            } else {
                assert_eq!(fs::read(&target).unwrap(), b"target must survive\n");
            }
            if image_link {
                assert!(!sidecar.exists());
            } else {
                assert!(!image.exists(), "sidecar refusal must roll back new image");
            }
        }
    }
}

#[cfg(feature = "source")]
#[test]
fn source_cli_sidecar_directory_failure_preserves_directory_and_source() {
    let scratch = Scratch::new();
    let source = scratch.0.join("main.kh");
    let image = scratch.0.join("main.kvm");
    let sidecar = scratch.0.join("main.kvm.trusted-sha256");
    fs::write(&source, "fn main()->i32{5i32}").unwrap();
    fs::create_dir(&sidecar).unwrap();
    fs::write(sidecar.join("keep"), b"directory contents\n").unwrap();
    refused_build(&source, &image);
    assert!(sidecar.is_dir());
    assert_eq!(
        fs::read(sidecar.join("keep")).unwrap(),
        b"directory contents\n"
    );
    #[cfg(unix)]
    assert!(!image.exists(), "creation failure must roll back new image");
}
