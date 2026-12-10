use khan::gpu::{self, NvidiaArchitecture, NvptxOptions};
use std::{fs, path::Path, process::Command};

const SAXPY: &str = "kernel saxpy(in x Buffer<f32>,inout y Buffer<f32>,a f32){y gpu.index a x gpu.index gpu.load * y gpu.index gpu.load + gpu.store}";
fn artifact(source: &str, architecture: NvidiaArchitecture) -> gpu::NvptxArtifact {
    let checked = gpu::compile(source, &Default::default(), &Default::default()).unwrap();
    gpu::emit_nvptx(&checked, &NvptxOptions { architecture }).unwrap()
}

#[test]
fn emitted_nvptx_ir_has_real_kernel_bounds_and_atomic_fault_abi() {
    let a = artifact(SAXPY, NvidiaArchitecture::Sm70);
    let ir = a.llvm_ir();
    assert!(ir.contains("define ptx_kernel void"));
    assert!(ir.contains("ptr addrspace(1) %b0, i64 %len0"));
    assert!(ir.contains("atomicrmw umin ptr addrspace(1) %fault"));
    assert!(
        ir.find("%short0 = icmp uge i64 %lane, %len0").unwrap() < ir.find("load float").unwrap()
    );
    assert!(
        !ir.contains("inbounds")
            && !ir.contains(" fast ")
            && !ir.contains("nsw")
            && !ir.contains("nuw")
    );
    assert_eq!(a.workgroup_size(), 64);
    assert_eq!(a.parameters().len(), 7);
    assert!(a.requires_float_domain());
    let dir = std::env::temp_dir().join(format!("khan-nvptx-ir-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("kernel.ll"), ir).unwrap();
    let output = Command::new("llvm-as")
        .arg(dir.join("kernel.ll"))
        .arg("-o")
        .arg(dir.join("kernel.bc"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn actual_llc_emits_inspectable_ptx_for_each_explicit_base_architecture() {
    for architecture in [
        NvidiaArchitecture::Sm70,
        NvidiaArchitecture::Sm80,
        NvidiaArchitecture::Sm90,
    ] {
        let a = artifact(SAXPY, architecture);
        let ptx = a.compile_ptx(Path::new("llc")).unwrap();
        assert!(
            ptx.ptx()
                .contains(&format!(".target {}", architecture.name()))
        );
        assert!(ptx.ptx().contains(".visible .entry"));
        assert!(ptx.ptx().contains("ld.global.b32") && ptx.ptx().contains("st.global.b32"));
        assert!(ptx.ptx().contains("mul.rn.f32") && ptx.ptx().contains("add.rn.f32"));
        assert!(ptx.ptx().contains("min.u32"));
        assert!(!ptx.ptx().contains("fma.") && !ptx.ptx().contains(".ftz"));
        assert_eq!(ptx.llvm_sha256().len(), 64);
        assert_eq!(ptx.ptx_sha256().len(), 64);
        assert!(ptx.tool_identity().version.contains("LLVM version"));
    }
}

#[test]
fn target_and_missing_tool_fail_closed() {
    for name in ["sm_90a", "sm_90f", "sm_100", "sm_20", "sm_70 -O3", ""] {
        assert!(NvidiaArchitecture::parse(name).is_err(), "{name}");
    }
    let a = artifact(SAXPY, NvidiaArchitecture::Sm70);
    assert!(a.compile_ptx(Path::new("/nonexistent/khan-llc")).is_err());
}

#[test]
fn argument_layout_and_float_domain_metadata_follow_checked_ir() {
    use gpu::NvptxParameterKind::*;
    let a = artifact(SAXPY, NvidiaArchitecture::Sm70);
    assert_eq!(
        a.parameters()
            .iter()
            .map(|p| (p.offset, p.size, p.alignment))
            .collect::<Vec<_>>(),
        vec![
            (0, 8, 8),
            (8, 8, 8),
            (16, 8, 8),
            (24, 8, 8),
            (32, 4, 4),
            (36, 4, 4),
            (40, 8, 8)
        ]
    );
    assert_eq!(a.parameters()[0].kind, StoragePointer { binding: 0 });
    assert_eq!(a.parameters()[1].kind, StorageLength { binding: 0 });
    assert_eq!(
        a.parameters()[4].kind,
        Scalar {
            parameter: 0,
            ty: gpu::GpuType::F32
        }
    );
    assert_eq!(a.parameters()[5].kind, LogicalLength);
    assert_eq!(a.parameters()[6].kind, FaultPointer);
    assert_eq!(a.bindings()[0].access, gpu::Access::Read);
    assert_eq!(a.bindings()[1].access, gpu::Access::InOut);
    let integer = artifact(
        "kernel k(inout y Buffer<u32>){y gpu.index 1u32 gpu.store}",
        NvidiaArchitecture::Sm80,
    );
    assert!(!integer.requires_float_domain());
    let float_intermediate = artifact(
        "kernel k(inout y Buffer<u32>){y gpu.index 0u32 1u32 0f32 1f32 < select gpu.store}",
        NvidiaArchitecture::Sm80,
    );
    assert!(float_intermediate.requires_float_domain());
    assert!(a.reflection().contains("\"parameterBytes\":48"));
}

#[test]
fn actual_integer_bool_select_and_signed_comparison_lowerings_compile() {
    for (source, expected) in [
        (
            "kernel k(in x Buffer<i32>,inout y Buffer<i32>,a i32,factor i32,flag bool){y gpu.index x gpu.index gpu.load a gpu.add.wrap a factor gpu.mul.wrap flag select gpu.store}",
            "mul.lo.s32",
        ),
        (
            "kernel k(in x Buffer<u32>,inout y Buffer<u32>,a u32){y gpu.index x gpu.index gpu.load a gpu.sub.wrap gpu.store}",
            "sub.s32",
        ),
        (
            "kernel k(in x Buffer<i32>,inout y Buffer<i32>,a i32){y gpu.index 1i32 2i32 x gpu.index gpu.load a < select gpu.store}",
            "setp.lt.s32",
        ),
        (
            "kernel k(in x Buffer<u32>,inout y Buffer<u32>,a u32){y gpu.index 1u32 2u32 x gpu.index gpu.load a < select gpu.store}",
            "setp.lt.u32",
        ),
    ] {
        let a = artifact(source, NvidiaArchitecture::Sm70);
        let ptx = a.compile_ptx(Path::new("llc")).unwrap();
        assert!(
            ptx.ptx().contains(expected),
            "missing {expected}: {}",
            ptx.ptx()
        );
        assert!(!a.llvm_ir().contains("nsw") && !a.llvm_ir().contains("nuw"));
    }
}

#[test]
fn emitter_budgets_and_actual_tool_failures_do_not_return_artifacts() {
    let limits = gpu::GpuLimits {
        max_artifact_bytes: 64,
        ..Default::default()
    };
    let checked = gpu::compile(SAXPY, &limits, &Default::default()).unwrap();
    assert_eq!(
        gpu::emit_nvptx(
            &checked,
            &NvptxOptions {
                architecture: NvidiaArchitecture::Sm70
            }
        )
        .unwrap_err()
        .code,
        "N002"
    );
    let a = artifact(SAXPY, NvidiaArchitecture::Sm70);
    assert_eq!(
        a.compile_ptx(Path::new("/usr/bin/false")).unwrap_err().code,
        "N003"
    );
    // A real LLVM parser failure is failure, never an admitted compiler artifact.
    let dir = std::env::temp_dir().join(format!("khan-nvptx-invalid-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("broken.ll");
    fs::write(
        &input,
        a.llvm_ir()
            .replace("define ptx_kernel void", "define ptx_kernel invalid_type"),
    )
    .unwrap();
    let result = Command::new("llc")
        .args(a.llc_args())
        .arg(&input)
        .arg("-o")
        .arg(dir.join("broken.ptx"))
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("error:"));
}

#[cfg(unix)]
#[test]
fn production_compiler_rejects_wrong_target_and_oversized_tool_output() {
    use std::os::unix::fs::PermissionsExt;
    let a = artifact(SAXPY, NvidiaArchitecture::Sm70);
    let dir = (0usize..)
        .find_map(|suffix| {
            let path = std::env::temp_dir()
                .join(format!("khan-nvptx-tools-{}-{suffix}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => Some(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(e) => panic!("reserve test directory: {e}"),
            }
        })
        .unwrap();
    let llc = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|p| p.join("llc"))
        .find(|p| p.is_file())
        .unwrap()
        .canonicalize()
        .unwrap();
    let wrapper = dir.join("wrong-target");
    let code = format!(
        "#include <string.h>\n#include <unistd.h>\nint main(int argc,char **argv){{argv[0]={llc:?};for(int i=1;i<argc;++i){{if(strcmp(argv[i],\"-mcpu=sm_70\")==0)argv[i]=\"-mcpu=sm_80\";if(strcmp(argv[i],\"-mattr=+ptx60\")==0)argv[i]=\"-mattr=+ptx70\";}}execv(argv[0],argv);return 127;}}\n",
        llc = llc.to_str().unwrap()
    );
    let build = |path: &Path, source: &str| {
        let c = path.with_extension("c");
        fs::write(&c, source).unwrap();
        // The compiler child owns the executable's writable descriptor. Wait
        // for it to exit before executing; concurrent test subprocesses cannot
        // inherit a parent-owned writable script descriptor.
        let result = Command::new("clang")
            .args(["-std=c11", "-Wall", "-Wextra", "-Werror"])
            .arg(c)
            .arg("-o")
            .arg(path)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    };
    build(&wrapper, &code);
    let error = a.compile_ptx(&wrapper).unwrap_err();
    assert_eq!(error.code, "N003");
    assert!(error.message.contains("disagrees"), "{error}");
    let oversized = dir.join("oversized");
    build(
        &oversized,
        "#include <stdio.h>\n#include <string.h>\nint main(int argc,char **argv){if(argc>1&&strcmp(argv[1],\"--version\")==0){puts(\"LLVM version test nvptx64\");return 0;}for(unsigned i=0;i<1048577u;++i)putchar('x');return 0;}\n",
    );
    let error = a.compile_ptx(&oversized).unwrap_err();
    assert_eq!(error.code, "N003");
    assert!(
        error.message.contains("budget") || error.message.contains("limit"),
        "{error}"
    );
}

#[cfg(target_os = "linux")]
mod native_tool_supervision {
    use super::*;
    use std::{
        path::PathBuf,
        time::{Duration, Instant},
    };

    struct Actors(PathBuf);

    impl Actors {
        fn create() -> Self {
            let dir = (0usize..)
                .find_map(|suffix| {
                    let path = std::env::temp_dir().join(format!(
                        "khan-nvptx-supervision-{}-{suffix}",
                        std::process::id()
                    ));
                    match fs::create_dir(&path) {
                        Ok(()) => Some(path),
                        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
                        Err(error) => panic!("reserve actor directory: {error}"),
                    }
                })
                .unwrap();
            Self(dir)
        }

        fn build(&self, tool: &str, mode: &str) -> PathBuf {
            let real_tool = std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .map(|directory| directory.join(tool))
                .find(|path| path.is_file())
                .map(|path| std::path::absolute(path).unwrap())
                .unwrap();
            let actor = self.0.join(format!("{tool}-{mode}"));
            let observation = actor.with_extension("observation");
            // This actor delegates compilation to the real selected compiler.
            // Only descendant lifetime and post-compilation failure are synthetic.
            let source = r#"
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
int main(int argc, char **argv) {
    argv[0] = @REAL_TOOL@;
    if (argc > 1 && strcmp(argv[1], "--version") == 0) {
        execv(argv[0], argv);
        return 127;
    }
    const char *output = NULL;
    for (int i = 1; i + 1 < argc; ++i)
        if (strcmp(argv[i], "-o") == 0 || strcmp(argv[i], "--output-file") == 0)
            output = argv[i + 1];
    if (output == NULL) return 125;
    pid_t compiler = fork();
    if (compiler < 0) return 124;
    if (compiler == 0) {
        execv(argv[0], argv);
        _exit(127);
    }
    int status;
    if (waitpid(compiler, &status, 0) != compiler ||
        !WIFEXITED(status) || WEXITSTATUS(status) != 0) return 123;
    struct stat artifact;
    struct rlimit limit;
    if (stat(output, &artifact) != 0 || getrlimit(RLIMIT_FSIZE, &limit) != 0)
        return 122;
    int ready[2];
    if (pipe(ready) != 0) return 121;
    pid_t descendant = fork();
    if (descendant < 0) return 120;
    if (descendant == 0) {
        close(ready[0]);
        if (write(ready[1], "r", 1) != 1) _exit(119);
        close(ready[1]);
        for (;;) pause();
    }
    close(ready[1]);
    char byte;
    if (read(ready[0], &byte, 1) != 1) return 118;
    close(ready[0]);
    FILE *note = fopen(@OBSERVATION@, "w");
    if (note == NULL) return 117;
    fprintf(note, "%ld %lld %llu %llu\n", (long)descendant,
            (long long)artifact.st_size, (unsigned long long)limit.rlim_cur,
            (unsigned long long)limit.rlim_max);
    if (fclose(note) != 0) return 116;
    if (strcmp(@MODE@, "failure") == 0) {
        fputs("actor fails after real artifact\n", stderr);
        return 7;
    }
    if (strcmp(@MODE@, "scratch-quota") == 0) {
        int scratch = open("unmonitored.scratch", O_WRONLY | O_CREAT | O_TRUNC, 0600);
        if (scratch < 0) return 115;
        char bytes[4096] = {0};
        for (;;) {
            if (write(scratch, bytes, sizeof(bytes)) < 0) return 114;
        }
    }
    return 0;
}
"#
            .replace("@REAL_TOOL@", &format!("{:?}", real_tool.to_str().unwrap()))
            .replace(
                "@OBSERVATION@",
                &format!("{:?}", observation.to_str().unwrap()),
            )
            .replace("@MODE@", &format!("{mode:?}"));
            let input = actor.with_extension("c");
            fs::write(&input, source).unwrap();
            let built = Command::new("clang")
                .args(["-std=c11", "-Wall", "-Wextra", "-Werror"])
                .arg(input)
                .arg("-o")
                .arg(&actor)
                .output()
                .unwrap();
            assert!(built.status.success(), "{built:?}");
            actor
        }

        fn assert_stopped_after_real_artifact(&self, actor: &Path) {
            let observation = fs::read_to_string(actor.with_extension("observation")).unwrap();
            let values: Vec<u64> = observation
                .split_whitespace()
                .map(|value| value.parse().unwrap())
                .collect();
            assert_eq!(values.len(), 4);
            let pid = values[0] as i32;
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match fs::read_to_string(format!("/proc/{pid}/stat")) {
                    Err(error)
                        if error.kind() == std::io::ErrorKind::NotFound
                            || error.raw_os_error() == Some(libc::ESRCH) =>
                    {
                        break;
                    }
                    Ok(stat) if stat.rsplit_once(") ").unwrap().1.starts_with('Z') => break,
                    Ok(_) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    state => {
                        unsafe {
                            libc::kill(pid, libc::SIGKILL);
                        }
                        panic!("compiler descendant remains runnable: {state:?}");
                    }
                }
            }
            assert!(values[1] > 0, "actor did not generate a real artifact");
            assert!(values[1] <= values[2], "real artifact exceeded quota");
            assert_eq!(values[2], 1_048_576, "caller did not apply artifact quota");
            assert_eq!(
                values[3], values[2],
                "child hard quota differs from soft quota"
            );
        }
    }

    impl Drop for Actors {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn real_ptx_and_cubin_routes_clean_descendants_and_never_seal_failed_or_quota_tools() {
        let actors = Actors::create();
        let artifact = artifact(SAXPY, NvidiaArchitecture::Sm70);
        let real_ptx = artifact.compile_ptx(Path::new("llc")).unwrap();
        for tool in ["llc", "ptxas"] {
            for mode in ["success", "failure", "scratch-quota"] {
                let actor = actors.build(tool, mode);
                let result = if tool == "llc" {
                    artifact.compile_ptx(&actor).map(|ptx| ptx.ptx().len())
                } else {
                    real_ptx
                        .compile_cubin(&actor)
                        .map(|cubin| cubin.cubin().len())
                };
                actors.assert_stopped_after_real_artifact(&actor);
                if mode == "success" {
                    assert!(result.unwrap() > 0);
                } else {
                    let error = result.unwrap_err();
                    assert_eq!(error.code, "N003");
                }
            }
        }
    }
}
