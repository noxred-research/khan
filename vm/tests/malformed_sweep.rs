//! P012-T01 malformed-image mutation corpus. Every mutant goes through the shipped verifier; nothing that fails
//! verification may execute, nothing may panic, and every accepted mutant must behave identically on the shipped CPU
//! session and the independent Python reference. `examples/mutation_sweep.rs` writes the same corpus as a receipt.
mod support;
#[path = "support/sweep.rs"]
mod sweep;
use khan_common_vm::*;
use support::*;

#[test]
fn sweep_never_panics_rejects_with_named_classes_and_accepted_mutants_agree_with_the_reference() {
    let mut sweep = sweep::Sweep::default();
    sweep.run_all();
    let execution = sweep.execute_accepted();
    let receipt = sweep.receipt(&execution);
    println!("MALFORMED_SWEEP_RECEIPT {receipt}");

    assert!(sweep.panics.is_empty(), "{:?}", sweep.panics);
    assert!(
        sweep.unknown_classes.is_empty(),
        "rejections outside the declared classes: {:?}",
        sweep.unknown_classes
    );
    assert!(execution.panics.is_empty(), "{:?}", execution.panics);
    assert!(
        execution.reference_mismatches.is_empty(),
        "CPU and reference disagree: {:?}",
        execution.reference_mismatches
    );
    assert_eq!(
        sweep.original_trust_accepted, 0,
        "a mutated image must never verify under the original image's trusted digest"
    );
    // The committed per-class fixtures all still reject with their named class (family `fixtures` is exactly that corpus).
    let declared: std::collections::BTreeSet<String> = schema()["malformed_classes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_owned())
        .collect();
    let fixtures: std::collections::BTreeSet<String> =
        sweep.families["fixtures"].classes.keys().cloned().collect();
    assert_eq!(fixtures, declared, "fixtures cover every declared class");
    // Every declared class is also reached by a generated family, not only by its committed fixture.
    let generated: std::collections::BTreeSet<String> = sweep
        .families
        .iter()
        .filter(|(name, _)| *name != "fixtures")
        .flat_map(|(_, f)| f.classes.keys().cloned())
        .collect();
    assert_eq!(generated.difference(&declared).count(), 0);
    assert_eq!(
        declared.difference(&generated).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "classes only reached by fixtures"
    );
    // With a guard removed (feature `mutations`) the corpus must observe a different verdict, for every class.
    #[cfg(feature = "mutations")]
    for class in &declared {
        assert!(
            sweep.guard_kills.get(class).copied().unwrap_or(0) > 0,
            "no sweep mutant detects removal of the {class} guard"
        );
    }
    // Scale: this is a corpus, not a spot check.
    let total: u64 = sweep.families.values().map(|f| f.mutants).sum();
    assert!(total >= 200_000, "corpus size {total}");
    assert!(
        execution.reference_equal >= 1_000,
        "accepted mutants compared against the reference: {}",
        execution.reference_equal
    );
    for family in [
        "bit_flip",
        "truncate",
        "word_boundary",
        "opcode_operand",
        "seeded_random",
    ] {
        assert!(
            sweep.families[family].mutants > 0 && !sweep.families[family].classes.is_empty(),
            "{family}"
        );
    }
    // Every hostile-length input is rejected as a length problem, never partially parsed.
    for a in sweep.accepted.values() {
        assert!(a.program.image().len() <= MAX_IMAGE_BYTES as usize);
    }
}

/// The verifier's dataflow budget is `sum over reachable instructions of (1 + stack depth)` against MAX_VERIFIER_WORK.
/// For several stack depths, the exact instruction count where the verifier flips from accept to `verifier_work` is
/// located through the shipped verifier and equals the independent closed-form prediction.
#[test]
fn verifier_work_budget_boundary_is_exact_for_every_stack_depth() {
    use khan_common_vm::Opcode::*;
    let build = |depth: u32, nops: u32| {
        let mut b = ImageBuilder::default();
        let r = b.register(ValueType::U32).unwrap();
        b.stack_limit = depth.max(1);
        // Pushed directly so the producer's own instruction bound does not mask the verifier's.
        let word = |op: Opcode, x: u32| InstructionWord {
            opcode: op as u32,
            x,
            y: 0,
            z: 0,
        };
        b.instructions.extend((0..depth).map(|_| word(PUSH, r)));
        b.instructions.extend((0..nops).map(|_| word(NOP, 0)));
        b.instructions.push(word(HALT, 0));
        b
    };
    let verdict = |depth: u32, nops: u32| -> Result<(), &'static str> {
        let raw = sweep::raw_image(&build(depth, nops));
        verify(&raw, trusted_for(&raw))
            .map(|_| ())
            .map_err(|e| e.class)
    };
    let mut report = Vec::new();
    for depth in [0u32, 1, 2, 4, 8, 16, 32, 63, 64] {
        // pushes at depth 0..depth-1 cost 1+k each; then (nops + HALT) cost 1+depth each.
        let fixed = u64::from(depth) + u64::from(depth) * u64::from(depth.saturating_sub(1)) / 2;
        let per = 1 + u64::from(depth);
        let budget = u64::from(MAX_VERIFIER_WORK);
        let predicted = (budget.saturating_sub(fixed) / per).saturating_sub(1); // largest nop count that still fits with HALT
        let instruction_limit = u64::from(MAX_INSTRUCTIONS) - u64::from(depth) - 1;
        let expect_boundary = predicted.min(instruction_limit);
        let at = expect_boundary as u32;
        assert_eq!(
            verdict(depth, at),
            Ok(()),
            "depth {depth}: {at} NOPs fit the budget"
        );
        if predicted < instruction_limit {
            assert_eq!(
                verdict(depth, at + 1),
                Err("verifier_work"),
                "depth {depth}: one more NOP exceeds the budget"
            );
        } else {
            assert_eq!(
                verdict(depth, at + 1),
                Err("declaration_limits"),
                "depth {depth}: instruction bound"
            );
        }
        report.push((depth, at));
    }
    println!("VERIFIER_WORK_BOUNDARY {report:?}");
}
