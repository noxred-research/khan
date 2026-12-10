use khan_browser_compiler::{MAX_SOURCE, compile};
use khan_common_vm::{CpuSession, GuestMemory, LaunchDescriptor, RunStatus, verify};

fn execute(source: &str, inputs: &[u32]) -> Vec<u32> {
    let image = compile(source, "main").unwrap();
    let proof = verify(image.bytes(), image.trusted_digest()).unwrap();
    let mut row = vec![0; proof.register_types().len()];
    assert_eq!(image.source_inputs().len(), inputs.len());
    for (register, input) in image.source_inputs().iter().zip(inputs) {
        row[*register as usize] = *input;
    }
    let mut vm = CpuSession::new(
        proof,
        LaunchDescriptor {
            lanes: 1,
            workgroup_size: 1,
            workgroups: [1, 1, 1],
            quantum: 256,
            fuel: 256,
            generation: 1,
        },
        GuestMemory::empty(),
        Some(vec![row]),
    )
    .unwrap();
    assert_eq!(vm.run().unwrap().status, RunStatus::Complete);
    vm.outputs()
        .unwrap()
        .into_iter()
        .map(|value| value.bits)
        .collect()
}
#[test]
fn previously_uncompiled_source_runs_through_independent_image_admission() {
    assert_eq!(
        execute("fn main(x i32)->i32{x 3i32 * 7i32 +}", &[10]),
        vec![37]
    );
    assert_eq!(
        execute("fn main()->i32{0i32 while {dup 8i32 <}{1i32 +}}", &[]),
        vec![8]
    );
    assert_eq!(
        execute("fn main(flag bool)->i32{flag if {19i32}else {-4i32}}", &[0]),
        vec![(-4i32) as u32]
    );
    assert_eq!(
        execute("fn main()->i32{-2147483648i32}", &[]),
        vec![0x8000_0000]
    );
}
#[test]
fn real_frontend_and_adapter_diagnostics_do_not_emit_an_image() {
    let bad = compile("fn main()->i32{true 1i32 +}", "main")
        .err()
        .unwrap();
    assert!(bad.code.starts_with('E'));
    assert!(bad.span.end > bad.span.start);
    for (source, start) in [
        ("fn main()->f32{2f32}", 0),
        ("fn helper()->i32{2i32} fn main()->i32{helper}", 23),
    ] {
        let rejected = compile(source, "main").err().unwrap();
        assert_eq!(rejected.code, "unsupported_source");
        assert_eq!(rejected.span, khan::Span::new(start, source.len()));
    }
    assert_eq!(
        compile("fn main(){}", "absent").err().unwrap().code,
        "unsupported_source"
    );
    assert!(compile(&" ".repeat(MAX_SOURCE + 1), "main").is_err());
}
