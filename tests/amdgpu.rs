use khan::{
    amdgpu::{self, AmdArchitecture, AmdCodeObjectPackage, AmdOptions},
    digest::sha256_hex,
    gpu,
};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
const SAXPY: &str = "kernel saxpy(in x Buffer<f32>,inout y Buffer<f32>,a f32){y gpu.index a x gpu.index gpu.load * y gpu.index gpu.load + gpu.store}";
fn artifact(source: &str, architecture: AmdArchitecture) -> amdgpu::AmdArtifact {
    let checked = gpu::compile(source, &Default::default(), &Default::default()).unwrap();
    amdgpu::emit(&checked, &AmdOptions { architecture }).unwrap()
}
fn compiled(artifact: &amdgpu::AmdArtifact) -> amdgpu::CompiledAmdArtifact {
    artifact
        .compile_code_object(Path::new("llc"), Path::new("ld.lld"))
        .unwrap()
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        for suffix in 0usize.. {
            let path = std::env::temp_dir()
                .join(format!("khan-amdgpu-test-{}-{suffix}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => panic!("reserve test directory: {e}"),
            }
        }
        unreachable!()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn run(command: &mut Command) -> String {
    let out = command.output().unwrap();
    assert!(
        out.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}
#[test]
fn checked_lowering_has_guarded_address_spaces_fault_and_no_contraction() {
    let a = artifact(SAXPY, AmdArchitecture::Gfx900);
    let ir = a.llvm_ir();
    assert!(ir.contains("define amdgpu_kernel void"));
    assert!(ir.contains("ptr addrspace(1) %b0, i64 %len0"));
    assert!(ir.contains("%base = mul i64 %block64, 64"));
    assert!(ir.contains("%outside = icmp uge i64 %lane, %length64"));
    assert!(ir.contains("%skip = or i1 %offaxis, %outside"));
    assert!(ir.contains("atomicrmw umin ptr addrspace(1) %fault"));
    assert!(ir.find("%short1 = icmp uge").unwrap() < ir.find("load float").unwrap());
    assert!(ir.contains("\"denormal-fp-math-f32\"=\"ieee\""));
    for flag in [" fast ", "contract ", "inbounds", " nsw ", " nuw "] {
        assert!(!ir.contains(flag));
    }
    assert!(a.llc_args().contains(&"-fp-contract=off".into()));
    let temp = Temp::new();
    fs::write(temp.0.join("kernel.ll"), ir).unwrap();
    run(Command::new("llvm-as")
        .arg(temp.0.join("kernel.ll"))
        .arg("-o")
        .arg(temp.0.join("kernel.bc")));
}
#[test]
fn actual_pipeline_emits_inspectable_hsa_code_objects_for_all_allowed_targets() {
    for architecture in [
        AmdArchitecture::Gfx900,
        AmdArchitecture::Gfx1030,
        AmdArchitecture::Gfx1100,
    ] {
        let a = artifact(SAXPY, architecture);
        let compiled = a
            .compile_code_object(Path::new("llc"), Path::new("ld.lld"))
            .unwrap();
        assert_eq!(&compiled.code_object()[..4], b"\x7fELF");
        assert_eq!(
            compiled.code_object_sha256(),
            sha256_hex(compiled.code_object())
        );
        assert_eq!(compiled.llvm_sha256(), sha256_hex(a.llvm_ir().as_bytes()));
        assert_eq!(
            compiled.reflection_sha256(),
            sha256_hex(a.reflection().as_bytes())
        );
        assert_eq!(
            AmdArchitecture::canonical_target_id(
                compiled.hsa_metadata()["amdhsa.target"].as_str().unwrap()
            ),
            architecture.target_id()
        );
        assert_eq!(
            compiled.hsa_metadata()["amdhsa.kernels"][0][".kernarg_segment_size"],
            48
        );
        let receipt = compiled.certificate();
        assert_eq!(receipt["codeObjectSha256"], compiled.code_object_sha256());
        assert_eq!(receipt["reflectionSha256"], compiled.reflection_sha256());
        assert_eq!(receipt["qualification"], "not-qualified");
        let temp = Temp::new();
        let output = temp.0.join("kernel.hsaco");
        fs::write(&output, compiled.code_object()).unwrap();
        let inspection = run(Command::new("llvm-readobj")
            .args(["--file-headers", "--notes", "--symbols"])
            .arg(&output));
        assert!(inspection.contains("EM_AMDGPU"));
        assert!(inspection.contains(a.entry_point()));
        assert!(inspection.contains(architecture.name()));
        let isa = run(Command::new("llvm-objdump").arg("-d").arg(&output));
        assert!(isa.contains("v_mul_f32"), "{isa}");
        assert!(isa.contains("v_add_f32"), "{isa}");
        assert!(
            !isa.contains("v_fma") && !isa.contains("v_fmac") && !isa.contains("v_mad"),
            "{isa}"
        );
    }
}
#[test]
fn parameter_layout_scalar_wire_and_float_domain_derive_from_checked_ir() {
    let a = artifact(SAXPY, AmdArchitecture::Gfx1030);
    assert_eq!(
        a.parameters()
            .iter()
            .map(|p| (p.offset, p.size, p.alignment))
            .collect::<Vec<_>>(),
        [
            (0, 8, 8),
            (8, 8, 8),
            (16, 8, 8),
            (24, 8, 8),
            (32, 4, 4),
            (36, 4, 4),
            (40, 8, 8)
        ]
    );
    assert_eq!(a.parameter_bytes(), 48);
    assert_eq!(
        a.parameters()[5].kind,
        amdgpu::AmdParameterKind::LogicalLength
    );
    assert_eq!(
        a.parameters()[6].kind,
        amdgpu::AmdParameterKind::FaultPointer
    );
    assert_eq!(a.bindings()[0].access, gpu::Access::Read);
    let integer = artifact(
        "kernel k(inout y Buffer<u32>){y gpu.index 1u32 gpu.store}",
        AmdArchitecture::Gfx1100,
    );
    assert!(!integer.requires_float_domain());
    let temp_float = artifact(
        "kernel k(inout y Buffer<u32>){y gpu.index 0u32 1u32 0f32 1f32 < select gpu.store}",
        AmdArchitecture::Gfx1100,
    );
    assert!(temp_float.requires_float_domain());
    let bools = artifact(
        "kernel k(inout y Buffer<u32>,flag bool){y gpu.index 0u32 1u32 flag select gpu.store}",
        AmdArchitecture::Gfx900,
    );
    let reflected: serde_json::Value = serde_json::from_str(bools.reflection()).unwrap();
    assert_eq!(reflected["parameters"][2]["wireType"], "u32");
    assert!(bools.llvm_ir().contains("icmp ne i32 %p0, 0"));
}
#[test]
fn schedules_and_logical_lane_extrema_keep_guarded_u64_arithmetic() {
    for size in [1, 64, 256] {
        let checked = gpu::compile(
            "kernel k(inout y Buffer<u32>){y gpu.index gpu.index gpu.store}",
            &Default::default(),
            &gpu::Schedule {
                workgroup_size: size,
            },
        )
        .unwrap();
        let a = amdgpu::emit(
            &checked,
            &AmdOptions {
                architecture: AmdArchitecture::Gfx1100,
            },
        )
        .unwrap();
        assert!(
            a.llvm_ir()
                .contains(&format!("%base = mul i64 %block64, {size}"))
        );
        let compiled = a
            .compile_code_object(Path::new("llc"), Path::new("ld.lld"))
            .unwrap();
        assert_eq!(
            compiled.hsa_metadata()["amdhsa.kernels"][0][".reqd_workgroup_size"],
            serde_json::json!([size, 1, 1])
        );
        let largest_lane = (u32::MAX as u64) * size as u64 + size as u64 - 1;
        assert!(largest_lane <= u64::MAX / 4);
        assert!(largest_lane >= u32::MAX as u64);
        assert!(
            a.llvm_ir().find("%outside = icmp uge").unwrap()
                < a.llvm_ir().find("trunc i64 %lane to i32").unwrap()
        );
    }
}
#[test]
fn checked_numeric_oracle_and_bounds_fail_without_cpu_replay() {
    let checked = gpu::compile("kernel k(in x Buffer<u32>,inout y Buffer<u32>){y gpu.index x gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}",&Default::default(),&Default::default()).unwrap();
    let result = gpu::evaluate(
        &checked,
        2,
        &[],
        vec![
            gpu::StorageData::U32(vec![u32::MAX, 0]),
            gpu::StorageData::U32(vec![0, 0]),
        ],
    )
    .unwrap();
    assert_eq!(result[1], gpu::StorageData::U32(vec![0, 1]));
    let error = gpu::evaluate(
        &checked,
        2,
        &[],
        vec![
            gpu::StorageData::U32(vec![1]),
            gpu::StorageData::U32(vec![0, 0]),
        ],
    )
    .unwrap_err();
    assert_eq!(error.code, "R005");
    // CPU oracle evidence is not device execution or fault readback qualification.
    assert!(
        artifact(SAXPY, AmdArchitecture::Gfx900)
            .reflection()
            .contains("bounds-only")
    );
}
#[test]
fn unsupported_targets_math_strict_mode_missing_tools_and_budgets_fail_closed() {
    for name in [
        "gfx908",
        "gfx900:xnack+",
        "gfx1100 -O3",
        "sm_80",
        "",
        "gfx1200",
    ] {
        assert!(AmdArchitecture::parse(name).is_err());
    }
    for source in [
        "kernel k(inout y Buffer<f32>){y gpu.index 1f32 2f32 / gpu.store}",
        "kernel k(inout y Buffer<f32>){y gpu.index 1f32 sin gpu.store}",
        "kernel k(inout y Buffer<f64>){y gpu.index 1f64 gpu.store}",
    ] {
        assert!(gpu::compile(source, &Default::default(), &Default::default()).is_err());
    }
    let strict = gpu::GpuLimits {
        numeric_mode: gpu::NumericMode::Strict,
        ..Default::default()
    };
    assert!(gpu::compile(SAXPY, &strict, &Default::default()).is_err());
    let bounded = gpu::GpuLimits {
        max_artifact_bytes: 64,
        ..Default::default()
    };
    let checked = gpu::compile(SAXPY, &bounded, &Default::default()).unwrap();
    assert_eq!(
        amdgpu::emit(
            &checked,
            &AmdOptions {
                architecture: AmdArchitecture::Gfx900
            }
        )
        .unwrap_err()
        .code,
        "A002"
    );
    let a = artifact(SAXPY, AmdArchitecture::Gfx900);
    for (llc, linker) in [
        ("/nonexistent/llc", "ld.lld"),
        ("llc", "/nonexistent/ld.lld"),
        ("/usr/bin/false", "ld.lld"),
        ("llc", "/usr/bin/false"),
    ] {
        assert_eq!(
            a.compile_code_object(Path::new(llc), Path::new(linker))
                .unwrap_err()
                .code,
            "A003"
        );
    }
}
#[cfg(unix)]
#[test]
fn wrong_target_malformed_output_overflow_and_changed_input_never_mint_certificate() {
    let temp = Temp::new();
    let llc = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|p| p.join("llc"))
        .find(|p| p.is_file())
        .unwrap()
        .canonicalize()
        .unwrap();
    let build = |name: &str, source: &str| {
        let c = temp.0.join(format!("{name}.c"));
        let binary = temp.0.join(name);
        fs::write(&c, source).unwrap();
        run(Command::new("clang")
            .args(["-std=c11", "-Wall", "-Wextra", "-Werror"])
            .arg(&c)
            .arg("-o")
            .arg(&binary));
        binary
    };
    let wrong = build(
        "wrong",
        &format!(
            "#include <string.h>\n#include <unistd.h>\nint main(int argc,char **argv){{argv[0]={llc:?};for(int i=1;i<argc;i++)if(strcmp(argv[i],\"-mcpu=gfx900\")==0)argv[i]=\"-mcpu=gfx1030\";execv(argv[0],argv);return 127;}}\n",
            llc = llc.to_str().unwrap()
        ),
    );
    let a = artifact(SAXPY, AmdArchitecture::Gfx900);
    let err = a
        .compile_code_object(&wrong, Path::new("ld.lld"))
        .unwrap_err();
    assert_eq!(err.code, "A003");
    let malformed = build(
        "malformed",
        &format!(
            "#include <string.h>\n#include <unistd.h>\n#include <stdio.h>\nint main(int argc,char **argv){{if(argc>1&&strcmp(argv[1],\"--version\")==0){{argv[0]={llc:?};execv(argv[0],argv);return 127;}}for(int i=1;i+1<argc;i++)if(strcmp(argv[i],\"-o\")==0){{FILE *f=fopen(argv[i+1],\"wb\");if(!f)return 1;fputs(\"wrong ELF\",f);fclose(f);return 0;}}return 1;}}\n",
            llc = llc.to_str().unwrap()
        ),
    );
    assert_eq!(
        a.compile_code_object(&malformed, Path::new("ld.lld"))
            .unwrap_err()
            .code,
        "A003"
    );
    let oversized = build(
        "oversized",
        &format!(
            "#include <string.h>\n#include <unistd.h>\n#include <stdio.h>\nint main(int argc,char **argv){{if(argc>1&&strcmp(argv[1],\"--version\")==0){{argv[0]={llc:?};execv(argv[0],argv);return 127;}}for(unsigned i=0;i<1048577u;i++)putchar('x');return 0;}}\n",
            llc = llc.to_str().unwrap()
        ),
    );
    assert_eq!(
        a.compile_code_object(&oversized, Path::new("ld.lld"))
            .unwrap_err()
            .code,
        "A003"
    );
    let changed = build(
        "changed",
        &format!(
            "#include <string.h>\n#include <unistd.h>\n#include <stdio.h>\n#include <sys/wait.h>\nint main(int argc,char **argv){{argv[0]={llc:?};if(argc>1&&strcmp(argv[1],\"--version\")==0){{execv(argv[0],argv);return 127;}}pid_t p=fork();if(p==0){{execv(argv[0],argv);_exit(127);}}int s;if(p<0||waitpid(p,&s,0)<0||!WIFEXITED(s)||WEXITSTATUS(s)!=0)return 1;FILE *f=fopen(\"kernel.ll\",\"ab\");if(!f)return 1;fputs(\"; tampered\\n\",f);fclose(f);return 0;}}\n",
            llc = llc.to_str().unwrap()
        ),
    );
    let err = a
        .compile_code_object(&changed, Path::new("ld.lld"))
        .unwrap_err();
    assert_eq!(err.code, "A003");
}

#[test]
fn actual_cli_binds_code_object_bytes_and_preserves_existing_outputs() {
    let temp = Temp::new();
    let source = temp.0.join("kernel.kh");
    fs::write(&source, SAXPY).unwrap();
    let output = temp.0.join("kernel.hsaco");
    let build = || {
        Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(&source)
            .args(["--target", "amdgpu", "--gpu-arch", "gfx1030", "-o"])
            .arg(&output)
            .output()
            .unwrap()
    };
    let observation = build();
    assert!(
        observation.status.success(),
        "{}",
        String::from_utf8_lossy(&observation.stderr)
    );
    let bytes = fs::read(&output).unwrap();
    let receipt = fs::read(output.with_extension("amdgpu.json")).unwrap();
    let contract: serde_json::Value = serde_json::from_slice(&receipt).unwrap();
    assert_eq!(contract["codeObjectSha256"], sha256_hex(&bytes));
    assert_eq!(
        contract["reflectionSha256"],
        sha256_hex(&fs::read(output.with_extension("reflect.json")).unwrap())
    );
    let inspection = run(Command::new("llvm-readobj")
        .args(["--file-headers", "--notes"])
        .arg(&output));
    assert!(inspection.contains("gfx1030"), "{inspection}");
    let rejected = build();
    assert!(!rejected.status.success());
    assert_eq!(fs::read(&output).unwrap(), bytes);
    assert_eq!(
        fs::read(output.with_extension("amdgpu.json")).unwrap(),
        receipt
    );
    assert_eq!(fs::read_to_string(source).unwrap(), SAXPY);
}

#[cfg(unix)]
#[test]
fn actual_cli_refuses_source_hard_link_and_unsupported_target_before_output() {
    let temp = Temp::new();
    let source = temp.0.join("kernel.kh");
    fs::write(&source, SAXPY).unwrap();
    let alias = temp.0.join("alias.hsaco");
    fs::hard_link(&source, &alias).unwrap();
    for (architecture, output) in [
        ("gfx900", &alias),
        ("gfx900:xnack+", &temp.0.join("unsupported.hsaco")),
    ] {
        let observation = Command::new(env!("CARGO_BIN_EXE_khan"))
            .arg("build")
            .arg(&source)
            .args(["--target", "amdgpu", "--gpu-arch", architecture, "-o"])
            .arg(output)
            .output()
            .unwrap();
        assert!(!observation.status.success());
        assert_eq!(fs::read_to_string(&alias).unwrap(), SAXPY);
        assert_eq!(fs::read_to_string(&source).unwrap(), SAXPY);
        assert!(!output.with_extension("amdgpu.json").exists());
        assert!(!output.with_extension("reflect.json").exists());
        if output != &alias {
            assert!(!output.exists());
        }
    }
}

#[test]
fn actual_aot_package_moves_images_and_selects_exact_members_in_every_insertion_order() {
    let expected = artifact(SAXPY, AmdArchitecture::Gfx900);
    let architectures = [
        AmdArchitecture::Gfx900,
        AmdArchitecture::Gfx1030,
        AmdArchitecture::Gfx1100,
    ];
    let originals: Vec<_> = architectures
        .iter()
        .map(|&architecture| compiled(&artifact(SAXPY, architecture)))
        .collect();
    let mut manifest = None;
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let images: Vec<_> = order
            .iter()
            .map(|&index| originals[index].clone())
            .collect();
        let allocations: Vec<_> = images
            .iter()
            .map(|image| {
                (
                    image.artifact().architecture(),
                    image.code_object().as_ptr(),
                )
            })
            .collect();
        let package = AmdCodeObjectPackage::new(images).unwrap();
        assert_eq!(
            package
                .images()
                .iter()
                .map(|image| image.artifact().architecture())
                .collect::<Vec<_>>(),
            [
                AmdArchitecture::Gfx1030,
                AmdArchitecture::Gfx1100,
                AmdArchitecture::Gfx900
            ]
        );
        for (index, &architecture) in architectures.iter().enumerate() {
            let selected = package.select(architecture, &expected).unwrap();
            assert_eq!(selected.artifact().architecture(), architecture);
            assert_eq!(
                selected.code_object_sha256(),
                originals[index].code_object_sha256()
            );
            assert_eq!(selected.code_object(), originals[index].code_object());
            assert_eq!(
                selected.code_object().as_ptr(),
                allocations
                    .iter()
                    .find(|(target, _)| *target == architecture)
                    .unwrap()
                    .1
            );
            assert!(
                package
                    .images()
                    .iter()
                    .any(|image| std::ptr::eq(image, selected))
            );
        }
        let current = package.manifest();
        assert_eq!(current["schemaVersion"], 1);
        assert_eq!(current["kind"], "khan-native-amdgpu-package");
        assert_eq!(current["runtimeCompilation"], false);
        assert_eq!(current["qualification"], "not-qualified");
        assert_eq!(current["sourceSha256"], sha256_hex(SAXPY.as_bytes()));
        let members = current["images"].as_array().unwrap();
        assert_eq!(members.len(), 3);
        for (member, image) in members.iter().zip(package.images()) {
            assert_eq!(
                member["architecture"],
                image.artifact().architecture().name()
            );
            assert_eq!(member["sourceSha256"], current["sourceSha256"]);
            assert_eq!(member["contractSha256"], current["contractSha256"]);
            assert_eq!(member["codeObjectSha256"], sha256_hex(image.code_object()));
            assert_eq!(member["codeObjectVersion"], 4);
            assert_eq!(
                member["targetId"],
                image.artifact().architecture().target_id()
            );
            assert_eq!(member["tools"].as_array().unwrap().len(), 2);
        }
        if let Some(previous) = &manifest {
            assert_eq!(&current, previous);
        } else {
            manifest = Some(current);
        }
    }
    assert_ne!(originals[0].llvm_sha256(), originals[1].llvm_sha256());
    assert_ne!(
        originals[0].reflection_sha256(),
        originals[1].reflection_sha256()
    );
}

#[test]
fn actual_aot_package_rejects_empty_duplicates_count_source_schedule_and_missing_exact_target() {
    let expected = artifact(SAXPY, AmdArchitecture::Gfx900);
    let base = compiled(&expected);
    assert_eq!(AmdCodeObjectPackage::new(vec![]).unwrap_err().code, "A003");
    assert_eq!(
        AmdCodeObjectPackage::new(vec![base.clone(), base.clone()])
            .unwrap_err()
            .code,
        "A003"
    );
    // Count quota is reachable with sealed images; individual producer limits
    // already bound each accepted member to 1 MiB and the package to 3 MiB.
    assert_eq!(
        AmdCodeObjectPackage::new(vec![base.clone(), base.clone(), base.clone(), base.clone()])
            .unwrap_err()
            .code,
        "A003"
    );
    let package = AmdCodeObjectPackage::new(vec![base.clone()]).unwrap();
    assert_eq!(
        package
            .select(AmdArchitecture::Gfx900, &expected)
            .unwrap()
            .code_object_sha256(),
        base.code_object_sha256()
    );
    for missing in [AmdArchitecture::Gfx1030, AmdArchitecture::Gfx1100] {
        assert_eq!(package.select(missing, &expected).unwrap_err().code, "A003");
    }
    let changed_source = SAXPY.replace(" * ", " + ");
    let changed = artifact(&changed_source, AmdArchitecture::Gfx1030);
    assert_eq!(changed.parameters(), expected.parameters());
    assert_eq!(changed.bindings(), expected.bindings());
    assert_eq!(
        package
            .select(AmdArchitecture::Gfx900, &changed)
            .unwrap_err()
            .code,
        "A003"
    );
    let changed_image = compiled(&changed);
    assert_eq!(
        changed_image.certificate()["contractSha256"],
        base.certificate()["contractSha256"]
    );
    assert_ne!(
        changed_image.certificate()["sourceSha256"],
        base.certificate()["sourceSha256"]
    );
    assert_eq!(
        AmdCodeObjectPackage::new(vec![base.clone(), changed_image])
            .unwrap_err()
            .code,
        "A003"
    );
    let checked = gpu::compile(
        SAXPY,
        &Default::default(),
        &gpu::Schedule { workgroup_size: 32 },
    )
    .unwrap();
    let rescheduled = amdgpu::emit(
        &checked,
        &AmdOptions {
            architecture: AmdArchitecture::Gfx1100,
        },
    )
    .unwrap();
    assert_eq!(rescheduled.parameters(), expected.parameters());
    assert_eq!(rescheduled.bindings(), expected.bindings());
    assert_eq!(
        package
            .select(AmdArchitecture::Gfx900, &rescheduled)
            .unwrap_err()
            .code,
        "A003"
    );
    let rescheduled_image = compiled(&rescheduled);
    assert_eq!(
        rescheduled_image.certificate()["sourceSha256"],
        base.certificate()["sourceSha256"]
    );
    assert_ne!(
        rescheduled_image.certificate()["contractSha256"],
        base.certificate()["contractSha256"]
    );
    assert_eq!(
        AmdCodeObjectPackage::new(vec![base, rescheduled_image])
            .unwrap_err()
            .code,
        "A003"
    );
}

#[test]
fn actual_aot_package_keeps_verified_ir_identity_distinct_from_source_bytes_and_binds_layout() {
    let from_source = gpu::compile(SAXPY, &Default::default(), &Default::default()).unwrap();
    let verified = gpu::verify(
        from_source.ir().clone(),
        &Default::default(),
        &Default::default(),
    )
    .unwrap();
    let independently_verified = gpu::verify(
        from_source.ir().clone(),
        &Default::default(),
        &Default::default(),
    )
    .unwrap();
    let expected = amdgpu::emit(
        &verified,
        &AmdOptions {
            architecture: AmdArchitecture::Gfx900,
        },
    )
    .unwrap();
    let other = amdgpu::emit(
        &independently_verified,
        &AmdOptions {
            architecture: AmdArchitecture::Gfx1030,
        },
    )
    .unwrap();
    let package = AmdCodeObjectPackage::new(vec![compiled(&other), compiled(&expected)]).unwrap();
    assert_eq!(
        package
            .select(AmdArchitecture::Gfx1030, &expected)
            .unwrap()
            .artifact()
            .architecture(),
        AmdArchitecture::Gfx1030
    );
    let textual = artifact(SAXPY, AmdArchitecture::Gfx900);
    assert_eq!(textual.llvm_ir(), expected.llvm_ir());
    assert_eq!(textual.parameters(), expected.parameters());
    assert_eq!(
        package
            .select(AmdArchitecture::Gfx900, &textual)
            .unwrap_err()
            .code,
        "A003"
    );
    assert_eq!(
        AmdCodeObjectPackage::new(vec![compiled(&textual), compiled(&other)])
            .unwrap_err()
            .code,
        "A003"
    );
    let extra_scalar_source = SAXPY.replace("a f32", "a f32,b u32");
    let extra_scalar = artifact(&extra_scalar_source, AmdArchitecture::Gfx1100);
    assert_eq!(textual.bindings(), extra_scalar.bindings());
    assert_ne!(textual.parameters(), extra_scalar.parameters());
    let extra_image = compiled(&extra_scalar);
    assert_ne!(
        extra_image.certificate()["contractSha256"],
        package.manifest()["contractSha256"]
    );
    assert_eq!(
        package
            .select(AmdArchitecture::Gfx900, &extra_scalar)
            .unwrap_err()
            .code,
        "A003"
    );
    assert_eq!(
        AmdCodeObjectPackage::new(vec![compiled(&textual), extra_image])
            .unwrap_err()
            .code,
        "A003"
    );
}
