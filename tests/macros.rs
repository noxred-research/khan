use khan::{
    digest::sha256_hex,
    eval::{RunLimits, Value, execute},
    macros::{
        CompileExpandedError, DeclaredInput, Execution, ExpandRequest, InputKind, MacroError,
        OriginKind, UntrustedExpansion, compile_expanded, expand,
        wire::{decode_expansion, decode_request, encode_expansion, encode_request},
    },
    source::Span,
};

fn request(source: &str) -> ExpandRequest {
    ExpandRequest::new("test.kh", source, &sha256_hex(b"khan-macro-test-compiler"))
}

fn answer(request: &ExpandRequest) -> i64 {
    let (_, program) = compile_expanded(request).unwrap_or_else(|e| panic!("{e}"));
    let result = execute(&program, "answer", vec![], &RunLimits::default()).unwrap();
    match result.values.as_slice() {
        [Value::I64(v)] => *v,
        other => panic!("unexpected values {other:?}"),
    }
}

fn fails(request: &ExpandRequest) -> MacroError {
    expand(request).expect_err("expansion must be rejected")
}

fn input(name: &str, kind: InputKind, bytes: &[u8]) -> DeclaredInput {
    DeclaredInput::new(name, kind, &sha256_hex(bytes), bytes.to_vec()).unwrap()
}

#[test]
fn cpu_profile_cannot_enter_macro_expansion_or_its_old_wire_contract() {
    let mut req = request("fn answer() -> i64 effects [] { 42 }");
    req.profile = khan::check::LanguageProfile::CpuConcurrencyExperiment0;
    assert_eq!(fails(&req).code, "MX202");
    assert_eq!(encode_request(&req).unwrap_err().code, "MX202");
}

#[test]
fn comptime_evaluation_feeds_the_real_compiler_to_an_independent_result() {
    let source = "comptime { fn triple(x i64) -> i64 { x 3 * } }\n\
                  macro scaled { ( $x:int ) => { $x $eval(triple $x) + } }\n\
                  fn answer() -> i64 { scaled!(14) }";
    let req = request(source);
    let expansion = expand(&req).unwrap();
    assert!(!expansion.expanded().contains("comptime") && !expansion.expanded().contains("macro"));
    assert!(
        expansion.expanded().contains("14 42 +"),
        "{}",
        expansion.expanded()
    );
    // 14 + triple(14), computed here rather than by the expander or evaluator.
    assert_eq!(answer(&req), 14 + 14 * 3);
}

#[test]
fn template_binders_are_hygienic_in_both_directions() {
    let source = "macro doubled { ( $x:tt ) => { $x let tmp tmp tmp + } }\n\
                  fn answer() -> i64 { 5 let tmp doubled!(tmp) }";
    let req = request(source);
    let expansion = expand(&req).unwrap();
    // The user's `tmp` stays; the template's binder is renamed and collision-free.
    assert!(
        expansion.expanded().contains("let tmp "),
        "{}",
        expansion.expanded()
    );
    assert!(
        expansion.expanded().contains("tmp_m0"),
        "{}",
        expansion.expanded()
    );
    assert_eq!(answer(&req), 10);
    // A user atom already spelled like the fresh name forces another one.
    let source = "macro doubled { ( $x:tt ) => { $x let tmp tmp tmp + } }\n\
                  fn answer() -> i64 { 5 let tmp_m0 doubled!(tmp_m0) }";
    let req = request(source);
    assert_eq!(answer(&req), 10);
    assert!(expand(&req).unwrap().expanded().contains("tmp_m0x"));
}

#[test]
fn repetitions_and_empty_matches_expand_exactly() {
    let source = "macro sum { ( $( $x:int ),* ) => { 0 $( $x + )* } }\n\
                  fn answer() -> i64 { sum!(1, 2, 3, 4) sum!() + }";
    assert_eq!(answer(&request(source)), 1 + 2 + 3 + 4);
    let source = "macro pair { ( $( $k:ident = $v:int );* ) => { 0 $( $v + )* } }\n\
                  fn answer() -> i64 { pair!(a = 5; b = 6) }";
    assert_eq!(answer(&request(source)), 11);
}

#[test]
fn identical_declared_inputs_give_byte_identical_results_and_distinct_keys() {
    let source = "macro two { () => { 1 1 + } }\nfn answer() -> i64 { two!() }";
    let a = expand(&request(source)).unwrap();
    let b = expand(&request(source)).unwrap();
    assert_eq!(a, b);
    assert_eq!(a.manifest_text(), b.manifest_text());
    assert_eq!(a.span_map_bytes(), b.span_map_bytes());
    let base = request(source);
    let mut variants = vec![base.clone()];
    let mut v = base.clone();
    v.source.push(' ');
    variants.push(v);
    let mut v = base.clone();
    v.seed = Some(1);
    variants.push(v);
    let mut v = base.clone();
    v.limits.max_expansions += 1;
    variants.push(v);
    let mut v = base.clone();
    v.compiler_sha256 = sha256_hex(b"other");
    variants.push(v);
    let mut v = base.clone();
    v.inputs.push(input("x", InputKind::Tokens, b"1"));
    variants.push(v);
    let digests: Vec<_> = variants
        .iter()
        .map(|r| sha256_hex(&encode_request(r).unwrap()))
        .collect();
    for i in 0..digests.len() {
        for j in i + 1..digests.len() {
            assert_ne!(
                digests[i], digests[j],
                "variants {i} and {j} share a cache key"
            );
        }
    }
}

#[test]
fn in_process_manifest_claims_no_os_isolation() {
    let req = request("fn answer() -> i64 { 1 }");
    let expansion = expand(&req).unwrap();
    assert_eq!(expansion.manifest().execution, Execution::InProcess);
    let text = expansion.manifest_text();
    assert!(text.contains("os-isolation none"), "{text}");
    assert!(text.contains("determinism declared-input-transform"));
    assert!(!text.contains("hermetic"));
    assert!(text.contains("external-generators not-executed-by-this-engine"));
}

#[test]
fn diagnostics_map_back_through_macro_origins() {
    let source = "macro bad { () => { nosuchword } }\nfn answer() -> i64 { bad!() }";
    let req = request(source);
    let mapped = match compile_expanded(&req).unwrap_err() {
        CompileExpandedError::Compile(mapped) => mapped,
        other => panic!("expected a compiler diagnostic, got {other}"),
    };
    assert_eq!(&source[mapped.span.start..mapped.span.end], "bad!()");
    assert_eq!(mapped.trace.len(), 1);
    assert_eq!(mapped.trace[0].macro_name, "bad");
    assert!(
        source[mapped.trace[0].definition.start..mapped.trace[0].definition.end]
            .starts_with("macro bad")
    );

    // Verbatim source tokens map to their exact original bytes.
    let fixed = request(&source.replace("nosuchword", "1"));
    let expansion = expand(&fixed).unwrap();
    let at = expansion.expanded().find("answer").unwrap();
    let located = expansion.locate(Span::new(at, at + 6));
    assert!(located.trace.is_empty());
    assert!(located.origins.iter().all(|o| o.kind == OriginKind::Source));
    assert_eq!(
        &fixed.source[located.span.start..located.span.end],
        "answer"
    );
}

#[test]
fn expansion_and_recursion_budgets_name_the_violated_budget() {
    let forever =
        "macro forever { ( $x:tt ) => { forever!($x) } }\nfn answer() -> i64 { forever!(1) }";
    let mut req = request(forever);
    req.limits.max_expansion_depth = 8;
    let e = fails(&req);
    assert_eq!((e.code, e.budget), ("MX104", Some("expansion-depth")));

    let mut req = request(forever);
    req.limits.max_expansion_depth = 200;
    req.limits.max_expansions = 5;
    assert_eq!(fails(&req).budget, Some("expansions"));

    // Exponential growth is stopped by the generated-token precharge, not after allocation.
    let dup = "macro dup { ( $( $x:tt )* ) => { $( $x )* $( $x )* } }\nfn answer() -> i64 { dup!(dup!(dup!(dup!(dup!(dup!(1)))))) }";
    let mut req = request(dup);
    req.limits.max_generated_tokens = 20;
    let e = fails(&req);
    assert_eq!((e.code, e.budget), ("MX108", Some("generated-tokens")));

    let sum = "macro sum { ( $( $x:int ),* ) => { 0 $( $x + )* } }\nfn answer() -> i64 { sum!(1,2,3,4,5,6,7,8,9) }";
    let mut req = request(sum);
    req.limits.max_repetitions = 3;
    assert_eq!(fails(&req).budget, Some("repetitions"));
    let mut req = request(sum);
    req.limits.max_match_steps = 6;
    assert_eq!(fails(&req).budget, Some("match-steps"));

    let mut req = request(sum);
    req.limits.max_output_tokens = 4;
    assert_eq!(fails(&req).budget, Some("output-tokens"));
    let mut req = request(sum);
    req.limits.max_output_bytes = 16;
    assert_eq!(fails(&req).budget, Some("output-bytes"));

    let mut req = request(sum);
    req.limits.frontend.max_tokens = 10;
    assert_eq!(fails(&req).budget, Some("tokens"));
    let mut req = request(sum);
    req.limits.frontend.max_source_bytes = 10;
    assert_eq!(fails(&req).budget, Some("source-bytes"));
    let mut req = request(sum);
    req.limits.max_macros = 1;
    assert!(expand(&req).is_ok());
    let two = "macro a { () => { 1 } } macro b { () => { 2 } } fn answer() -> i64 { a!() }";
    let mut req = request(two);
    req.limits.max_macros = 1;
    assert_eq!(fails(&req).budget, Some("macros"));
}

#[test]
fn nesting_budgets_reject_deep_input_and_deep_macro_output() {
    let deep = format!(
        "fn answer() -> i64 {{ {}1{} }}",
        "(".repeat(300),
        ")".repeat(300)
    );
    let e = fails(&request(&deep));
    assert_eq!((e.code, e.budget), ("MX103", Some("nesting")));
    // A macro that wraps its argument in a group, repeatedly, exceeds nesting of its output.
    let wrap = "macro wrap { ( $( $x:tt )* ) => { ( $( $x )* ) } }\n\
                macro w2 { ( $( $x:tt )* ) => { wrap!(wrap!($( $x )*)) } }\n\
                macro w4 { ( $( $x:tt )* ) => { w2!(w2!($( $x )*)) } }\n\
                macro w8 { ( $( $x:tt )* ) => { w4!(w4!($( $x )*)) } }\n\
                fn answer() -> i64 { w8!(w8!(w8!(1))) }";
    let mut req = request(wrap);
    req.limits.max_nesting = 16;
    assert_eq!(fails(&req).budget, Some("nesting"));
}

#[test]
fn constant_evaluation_budgets_and_effects_are_rejected_not_executed() {
    let spin = "comptime { fn spin(x i64) -> i64 { x while { dup 0 >= } { 1 + } } }\n\
                macro m { () => { $eval(spin 0) } }\nfn answer() -> i64 { m!() }";
    let e = fails(&request(spin));
    assert_eq!((e.code, e.budget), ("MX113", Some("const-eval")));

    let effect = "comptime { fn shout() -> i64 { 7 println 7 } }\n\
                  macro m { () => { $eval(shout) } }\nfn answer() -> i64 { m!() }";
    let e = fails(&request(effect));
    assert_eq!(e.code, "MX006");
    assert!(e.message.contains("CE003"), "{e}");

    let broken = "comptime { fn bad() -> i64 { true } }\nfn answer() -> i64 { 1 }";
    assert_eq!(fails(&request(broken)).code, "MX005");

    let counted = "comptime { fn one() -> i64 { 1 } }\n\
                   macro m { () => { $eval(one) $eval(one) + $eval(one) + } }\nfn answer() -> i64 { m!() }";
    let mut req = request(counted);
    req.limits.max_evals = 2;
    assert_eq!(fails(&req).budget, Some("evals"));
    req.limits.max_evals = 3;
    assert_eq!(answer(&req), 3);

    let no_comptime = "macro m { () => { $eval(one) } }\nfn answer() -> i64 { m!() }";
    assert_eq!(fails(&request(no_comptime)).code, "MX006");
}

#[test]
fn declared_inputs_are_pinned_used_once_and_never_undeclared() {
    let source = "macro ten { () => { $include(ten) } }\nfn answer() -> i64 { ten!() }";
    let mut req = request(source);
    req.inputs = vec![
        input("blob", InputKind::Octets, &[1, 2, 3]),
        input("ten", InputKind::Tokens, b"7 3 +"),
    ];
    assert_eq!(answer(&req), 10);
    let expansion = expand(&req).unwrap();
    let used: Vec<_> = expansion
        .manifest()
        .inputs
        .iter()
        .map(|i| (i.name.as_str(), i.used))
        .collect();
    assert_eq!(used, vec![("blob", false), ("ten", true)]);
    assert!(
        expansion
            .manifest_text()
            .contains(&format!("input ten tokens {} used", sha256_hex(b"7 3 +")))
    );

    // Bytes that no longer match their pin are rejected before any expansion.
    let mut drifted = req.clone();
    drifted.inputs[1].bytes = b"7 4 +".to_vec();
    assert_eq!(fails(&drifted).code, "MX201");
    assert!(DeclaredInput::new("x", InputKind::Tokens, &sha256_hex(b"a"), b"b".to_vec()).is_err());
    // A repinned input is a different key, never a stale hit.
    let mut repinned = req.clone();
    repinned.inputs[1] = input("ten", InputKind::Tokens, b"7 4 +");
    assert_eq!(answer(&repinned), 11);
    assert_ne!(
        sha256_hex(&encode_request(&req).unwrap()),
        sha256_hex(&encode_request(&repinned).unwrap())
    );

    // Undeclared names, unsorted grants and macro syntax inside inputs are refused.
    let mut none = request(source);
    none.inputs = vec![input("other", InputKind::Tokens, b"1")];
    assert_eq!(fails(&none).code, "MX203");
    let mut unsorted = req.clone();
    unsorted.inputs.reverse();
    assert_eq!(fails(&unsorted).code, "MX202");
    let mut smuggle = request(source);
    smuggle.inputs = vec![input("ten", InputKind::Tokens, b"ten!()")];
    assert_eq!(fails(&smuggle).code, "MX204");
    let mut smuggle = request(source);
    smuggle.inputs = vec![input("ten", InputKind::Tokens, b"macro x { () => { 1 } }")];
    assert_eq!(fails(&smuggle).code, "MX204");

    // Octets become one escaped bytes literal.
    let blob = "macro blob { () => { $include(blob) } }\nfn answer() { blob!() }";
    let mut req = request(blob);
    req.inputs = vec![input("blob", InputKind::Octets, &[0, 255, 16])];
    assert!(
        expand(&req)
            .unwrap()
            .expanded()
            .contains("b\"\\x00\\xff\\x10\"")
    );
}

#[test]
fn randomness_requires_a_seed_and_matches_the_published_splitmix64_stream() {
    let source = "macro roll { () => { $rand(1 100) } }\nfn answer() -> i64 { roll!() }";
    let unseeded = request(source);
    assert_eq!(fails(&unseeded).code, "MX007");
    let mut seeded = request(source);
    seeded.seed = Some(0);
    // SplitMix64 reference: seed 0 first output is 0xE220A8397B1DCDAF; the range
    // reduction is rejection sampling over the same stream.
    let first = 0xE220_A839_7B1D_CDAFu64;
    let span = 100u64;
    assert!(first >= span.wrapping_neg() % span);
    let expected = 1 + (first % span) as i64;
    assert_eq!(answer(&seeded), expected);
    assert_eq!(answer(&seeded), expected);
    let manifest = expand(&seeded).unwrap().manifest_text();
    assert!(
        manifest.contains("seed 0\nprng khan-splitmix64-reject-v1\nrand-draws 1"),
        "{manifest}"
    );
    let mut other = seeded.clone();
    other.seed = Some(7);
    assert_ne!(
        expand(&seeded).unwrap().manifest_text(),
        expand(&other).unwrap().manifest_text(),
        "the granted seed is recorded in the manifest"
    );
    let bad = "macro roll { () => { $rand(9 1) } }\nfn answer() -> i64 { roll!() }";
    let mut req = request(bad);
    req.seed = Some(1);
    assert_eq!(fails(&req).code, "MX007");
    // The full i64 range uses every output bit.
    let full = "macro roll { () => { $rand(-9223372036854775808 9223372036854775807) } }\nfn answer() -> i64 { roll!() }";
    let mut req = request(full);
    req.seed = Some(0);
    assert_eq!(answer(&req), first as i64);
}

#[test]
fn unexpanded_or_smuggled_macro_syntax_never_reaches_the_compiler() {
    assert_eq!(
        fails(&request("fn answer() -> i64 { nope!(1) }")).code,
        "MX002"
    );
    assert_eq!(
        fails(&request("fn answer() -> i64 { nope! }")).code,
        "MX002"
    );
    assert_eq!(fails(&request("fn answer() -> i64 { $x }")).code, "MX004");
    let evil =
        "macro evil { () => { macro x { () => { 1 } } } }\nevil!()\nfn answer() -> i64 { 1 }";
    assert_eq!(fails(&request(evil)).code, "MX004");
    let nomatch = "macro one { ( a ) => { 1 } }\nfn answer() -> i64 { one!(b) }";
    assert_eq!(fails(&request(nomatch)).code, "MX002");
    assert_eq!(fails(&request("macro m { }")).code, "MX003");
    assert_eq!(
        fails(&request("macro m { ( $x:tt ) => { $y } }")).code,
        "MX003"
    );
    assert_eq!(
        fails(&request("macro m { () => { 1 } } macro m { () => { 2 } }")).code,
        "MX003"
    );
    assert_eq!(fails(&request("fn answer() -> i64 { ( 1 }")).code, "MX001");
}

#[test]
fn wire_forms_round_trip_and_structural_forgeries_fail_validation() {
    let source = "comptime { fn k() -> i64 { 6 } }\n\
                  macro m { ( $x:int ) => { $x let t t $eval(k) + } }\n\
                  fn answer() -> i64 { m!(36) }";
    let mut req = request(source);
    req.inputs = vec![input("a", InputKind::Octets, b"abc")];
    req.seed = Some(9);
    let decoded = decode_request(&encode_request(&req).unwrap()).unwrap();
    assert_eq!(
        encode_request(&decoded).unwrap(),
        encode_request(&req).unwrap()
    );
    let expansion = expand(&req).unwrap();
    let again = decode_expansion(&encode_expansion(&expansion), "MX620").unwrap();
    assert_eq!(again, expansion.to_untrusted());
    again.validate(&req).unwrap();
    // Truncation and an enormous element count are decoding errors, not allocations.
    let bytes = encode_expansion(&expansion);
    assert!(decode_expansion(&bytes[..bytes.len() - 3], "MX620").is_err());
    let mut huge = bytes.clone();
    let count_at = 8 + 8 + expansion.expanded().len();
    huge[count_at..count_at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode_expansion(&huge, "MX620").is_err());

    let forge = |f: &dyn Fn(&mut UntrustedExpansion)| {
        let mut e = expansion.to_untrusted();
        f(&mut e);
        e.validate(&req).expect_err("forgery accepted").code
    };
    // Each forgery below keeps every digest self-consistent where it can, so the
    // structural provenance checks (not just hashes) must reject it.
    assert_eq!(forge(&|e| e.expanded.push(' ')), "MX622");
    assert_eq!(
        forge(&|e| {
            e.map[0].origin.kind = OriginKind::Template;
            seal(e);
        }),
        "MX622"
    );
    assert_eq!(
        forge(&|e| {
            e.map[0].origin.span = Span::new(1, 2);
            seal(e);
        }),
        "MX622"
    );
    assert_eq!(
        forge(&|e| {
            e.expanded = e.expanded.replace("36", "37");
            seal(e);
        }),
        "MX622"
    );
    assert_eq!(
        forge(&|e| {
            e.expanded.push_str(" nope!(1)");
            seal(e);
        }),
        "MX622"
    );
    assert_eq!(forge(&|e| e.manifest.seed = None), "MX622");
    assert_eq!(
        forge(&|e| e.manifest.inputs[0].sha256 = sha256_hex(b"zzz")),
        "MX622"
    );
    assert_eq!(forge(&|e| e.expansions[0].parent = Some(3)), "MX622");
}

fn seal(e: &mut UntrustedExpansion) {
    e.manifest.expanded_sha256 = sha256_hex(e.expanded.as_bytes());
    e.manifest.map_sha256 = sha256_hex(&khan::macros::wire::span_map_bytes(&e.map));
}

#[test]
fn forged_computed_literals_never_become_trusted_and_authentic_macros_run() {
    // k returns 6, so m!(36) is honestly 42.
    let source = "comptime { fn k() -> i64 { 6 } }\n\
                  macro m { ( $x:int ) => { $x $eval(k) + } }\n\
                  fn answer() -> i64 { m!(36) }";
    let req = request(source);
    assert_eq!(answer(&req), 42);
    let honest = expand(&req).unwrap();

    // Same width, digests resealed, map unchanged: 36 + 9 would be 45.
    let mut forged = honest.to_untrusted();
    let computed = forged
        .map
        .iter()
        .find(|e| e.origin.kind == OriginKind::Generated)
        .expect("the $eval result is a generated token")
        .out;
    assert_eq!(&forged.expanded[computed.start..computed.end], "6");
    forged
        .expanded
        .replace_range(computed.start..computed.end, "9");
    seal(&mut forged);
    assert!(forged.expanded.contains("36 9 +"));
    // Structure and digests are all consistent: a computed value cannot be told
    // apart from a true one without recomputing it.
    forged
        .validate(&req)
        .expect("structurally valid by construction");
    // So untrusted data can never become an `Expansion` (the only thing the compiler
    // entry accepts) except by exact agreement with an independent rederivation.
    let rejected = forged.clone().into_verified(&req, expand).unwrap_err();
    assert_eq!(rejected.code, "MX622", "{rejected}");

    let verified = honest.to_untrusted().into_verified(&req, expand).unwrap();
    assert_eq!(verified, honest);
    let program = khan::macros::compile_expansion(&verified, &req).unwrap();
    let result = execute(&program, "answer", vec![], &RunLimits::default()).unwrap();
    assert_eq!(result.values, vec![Value::I64(42)]);
}

#[test]
fn one_or_more_repetition_requires_at_least_one_element() {
    let plus = "macro sum1 { ( $( $x:int ),+ ) => { 0 $( $x + )+ } }\n\
                fn answer() -> i64 { sum1!(1, 2, 3) }";
    assert_eq!(answer(&request(plus)), 6);
    let one = "macro sum1 { ( $( $x:int ),+ ) => { 0 $( $x + )+ } }\n\
               fn answer() -> i64 { sum1!(9) }";
    assert_eq!(answer(&request(one)), 9);
    let zero = "macro sum1 { ( $( $x:int ),+ ) => { 0 $( $x + )+ } }\n\
                fn answer() -> i64 { sum1!() }";
    assert_eq!(fails(&request(zero)).code, "MX002");
    // A template `+` over a `*`-matched variable rejects an empty sequence at transcription.
    let mismatch = "macro m { ( $( $x:int ),* ) => { 0 $( $x + )+ } }\n\
                    fn answer() -> i64 { m!() }";
    assert_eq!(fails(&request(mismatch)).code, "MX003");
    assert_eq!(answer(&request(&mismatch.replace("m!()", "m!(4, 5)"))), 9);
}

#[test]
fn template_function_parameters_are_hygienic_and_scoped() {
    let source = "macro sq { ( $name:ident ) => { fn $name ( x i64 ) -> i64 { x x * } } }\n\
                  sq!(square)\n\
                  fn answer() -> i64 { 7 square }";
    let req = request(source);
    let expansion = expand(&req).unwrap();
    assert!(
        expansion
            .expanded()
            .contains("fn square ( x_m0 i64 ) -> i64 {"),
        "{}",
        expansion.expanded()
    );
    assert!(
        expansion.expanded().contains("x_m0 x_m0 *"),
        "{}",
        expansion.expanded()
    );
    assert_eq!(answer(&req), 49);

    // A call-site atom spelled like the parameter is neither captured nor renamed.
    let capture = "macro f { ( $e:tt ) => { fn helper ( x i64 ) -> i64 { x $e + } } }\n\
                   f!(x)\n\
                   fn answer() -> i64 { 1 }";
    let expansion = expand(&request(capture)).unwrap();
    assert!(
        expansion.expanded().contains("x_m0 x +"),
        "{}",
        expansion.expanded()
    );
    assert!(
        compile_expanded(&request(capture)).is_err(),
        "call-site x must stay unbound inside helper"
    );

    // Scope: a template `let` binder is renamed only within its enclosing group.
    let scoped = "macro scoped { () => { ( let t t ) t } }\nfn answer() -> i64 { 1 }\nscoped!()";
    let expansion = expand(&request(scoped)).unwrap();
    assert!(
        expansion.expanded().contains("( let t_m0 t_m0 ) t"),
        "{}",
        expansion.expanded()
    );

    // Nested template group: the substituted call-site atom keeps its spelling even
    // when it collides with a template binder in scope.
    let nested = "macro n { ( $v:tt ) => { fn g ( p i64 ) -> i64 { p $v + } } }\n\
                  n!(p)\nfn answer() -> i64 { 1 }";
    let expansion = expand(&request(nested)).unwrap();
    assert!(
        expansion.expanded().contains("p_m0 p +"),
        "{}",
        expansion.expanded()
    );
}

#[test]
fn aggregate_generated_bytes_are_charged_before_every_allocation() {
    // 4095 captures each splice a 64 KiB octets input (262_147 literal bytes each):
    // about a gibibyte if only individual includes were bounded.
    let blob = vec![7u8; 65_536];
    let args = vec!["a"; 4095].join(" ");
    let source = format!(
        "macro m {{ ( $( $x:tt )* ) => {{ $( $x $include(blob) )* }} }}\nfn answer() {{ m!({args}) }}"
    );
    let mut req = request(&source);
    req.inputs = vec![input("blob", InputKind::Octets, &blob)];
    let started = std::time::Instant::now();
    let e = fails(&req);
    assert_eq!(
        (e.code, e.budget),
        ("MX114", Some("generated-bytes")),
        "{e}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );

    // The budget is exact and configurable: one include fits, a second does not.
    let two = "macro m { ( $( $x:tt )* ) => { $( $x $include(blob) )* } }\nfn answer() { m!(a b) }";
    let one = two.replace("m!(a b)", "m!(a)");
    let small = vec![1u8; 100];
    let mut req = request(&one);
    req.inputs = vec![input("blob", InputKind::Octets, &small)];
    req.limits.max_generated_bytes = 1200;
    assert!(expand(&req).is_ok());
    let mut req = request(two);
    req.inputs = vec![input("blob", InputKind::Octets, &small)];
    req.limits.max_generated_bytes = 1200;
    assert_eq!(fails(&req).budget, Some("generated-bytes"));

    // Substitution and repetition are charged too, not only includes.
    let sum = "macro sum { ( $( $x:int ),* ) => { 0 $( $x + )* } }\nfn answer() -> i64 { sum!(1,2,3,4,5,6) }";
    let mut req = request(sum);
    req.limits.max_generated_bytes = 500;
    assert_eq!(fails(&req).budget, Some("generated-bytes"));
}

#[test]
fn repetition_cap_is_exact_and_only_positive_candidates_count() {
    let ones = |n: usize| vec!["1"; n].join(",");
    let sum = |n: usize| {
        format!(
            "macro sum {{ ( $( $x:int ),* ) => {{ 0 $( $x + )* }} }}\nfn answer() -> i64 {{ sum!({}) }}",
            ones(n)
        )
    };
    // Exactly the cap is accepted; one more is rejected (small and default caps).
    let mut req = request(&sum(3));
    req.limits.max_repetitions = 3;
    assert_eq!(answer(&req), 3);
    let mut req = request(&sum(4));
    req.limits.max_repetitions = 3;
    assert_eq!(fails(&req).budget, Some("repetitions"));
    assert_eq!(answer(&request(&sum(4096))), 4096);
    let e = fails(&request(&sum(4097)));
    assert_eq!((e.code, e.budget), ("MX107", Some("repetitions")));
    // A trailing separator or end of input is a plain mismatch, never an extra cap error.
    let trailing =
        "macro sum { ( $( $x:int ),* ) => { 0 $( $x + )* } }\nfn answer() -> i64 { sum!(1,2,) }";
    let mut req = request(trailing);
    req.limits.max_repetitions = 2;
    assert_eq!(fails(&req).code, "MX002");
}

#[test]
fn declared_input_atoms_are_reserved_before_fresh_binder_names() {
    let source = "macro m { () => { 1 let t $include(blob) t + } }\nfn answer() -> i64 { m!() }";
    let mut req = request(source);
    req.inputs = vec![input("blob", InputKind::Tokens, b"2 let t_m0 t_m0")];
    let expansion = expand(&req).unwrap();
    assert!(
        expansion.expanded().contains("let t_m0x "),
        "{}",
        expansion.expanded()
    );
    // The template binder holds 1, the input binds its own t_m0 = 2: 1 + 2.
    assert_eq!(answer(&req), 3);
}

#[test]
fn sealed_expansion_rejects_every_mismatched_consuming_authority() {
    let source = "comptime { fn k() -> i64 { 6 } }\n\
                  macro m { ( $x:int ) => { $x $eval(k) + } }\n\
                  fn answer() -> i64 { m!(36) }";
    let mut req = request(source);
    req.inputs = vec![input("declared", InputKind::Tokens, b"1")];
    req.seed = Some(7);
    let expansion = expand(&req).unwrap();
    let checked = khan::macros::compile_expansion(&expansion, &req).unwrap();
    assert_eq!(
        execute(&checked, "answer", vec![], &RunLimits::default())
            .unwrap()
            .values,
        vec![Value::I64(42)]
    );
    let mut variants = Vec::new();
    let mut changed = req.clone();
    changed.source.push_str("\n# different original bytes");
    variants.push(changed);
    let mut changed = req.clone();
    changed.source_id = "other.kh".into();
    variants.push(changed);
    let mut changed = req.clone();
    changed.profile = khan::check::LanguageProfile::RowEffectsExperiment0;
    variants.push(changed);
    let mut changed = req.clone();
    changed.inputs.clear();
    variants.push(changed);
    let mut changed = req.clone();
    changed.inputs[0] = input("declared", InputKind::Tokens, b"2");
    variants.push(changed);
    let mut changed = req.clone();
    changed.seed = Some(8);
    variants.push(changed);
    let mut changed = req.clone();
    changed.limits.eval_steps += 1;
    variants.push(changed);
    let mut changed = req.clone();
    changed.compiler_sha256 = sha256_hex(b"another compiler");
    variants.push(changed);
    for changed in variants {
        let diagnostic = khan::macros::compile_expansion(&expansion, &changed)
            .expect_err("mismatched request must fail before parsing expanded source");
        assert_eq!(diagnostic.code, "MX622");
        assert_eq!(diagnostic.source_id, req.source_id);
        assert!(expansion.source_bundle(&changed).is_err());
    }

    let bundle = expansion.source_bundle(&req).unwrap();
    assert_eq!(bundle.original(), req.source);
    assert_eq!(bundle.request_bytes(), encode_request(&req).unwrap());
    assert_eq!(bundle.expanded(), expansion.expanded());
    assert_eq!(bundle.span_map_bytes(), expansion.span_map_bytes());
    assert_eq!(bundle.manifest_text(), expansion.manifest_text());
    // Independently assemble the exact domain and little-endian length fields.
    let mut bound = b"KMXBND\x01\0".to_vec();
    for bytes in [
        bundle.request_bytes(),
        bundle.expanded().as_bytes(),
        bundle.span_map_bytes(),
        bundle.manifest_text().as_bytes(),
    ] {
        bound.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        bound.extend_from_slice(bytes);
    }
    assert_eq!(bundle.sha256(), sha256_hex(&bound));
}

#[test]
fn canonical_request_aggregate_preflight_runs_before_hashing_or_encoding() {
    use khan::macros::wire::request_digest;
    use khan::macros::{MAX_INPUT_BYTES, MAX_INPUTS, MAX_REQUEST_BYTES};
    let mut req = request("fn answer() -> i64 { 1 }");
    req.inputs = (0..4)
        .map(|n| DeclaredInput {
            name: format!("input{n}"),
            kind: InputKind::Octets,
            // Intentionally wrong pins: aggregate overflow must be rejected before
            // the full input SHA scans (which would otherwise report MX201).
            sha256: "0".repeat(64),
            bytes: vec![0; MAX_INPUT_BYTES],
        })
        .collect();
    for error in [
        req.validate().unwrap_err(),
        req.canonical_request_bytes().unwrap_err(),
        encode_request(&req).unwrap_err(),
        request_digest(&req).unwrap_err(),
        expand(&req).unwrap_err(),
    ] {
        assert_eq!((error.code, error.budget), ("MX101", Some("request-bytes")));
    }
    // Precisely compute the aggregate framing overhead without a payload copy.
    let last = req.inputs.last_mut().unwrap();
    last.bytes.clear();
    let small_size = req.canonical_request_bytes().unwrap();
    let allowed_last = MAX_REQUEST_BYTES - small_size;
    req.inputs.last_mut().unwrap().bytes.resize(allowed_last, 0);
    assert_eq!(req.canonical_request_bytes().unwrap(), MAX_REQUEST_BYTES);
    req.inputs.last_mut().unwrap().bytes.push(0);
    assert_eq!(
        req.canonical_request_bytes().unwrap_err().budget,
        Some("request-bytes")
    );
    assert!(encode_request(&req).is_err());

    let mut small = request("fn answer() -> i64 { 2 }");
    small.inputs = vec![input("blob", InputKind::Octets, b"abc")];
    for seed in [None, Some(1)] {
        small.seed = seed;
        assert_eq!(
            small.canonical_request_bytes().unwrap(),
            encode_request(&small).unwrap().len()
        );
    }
    small.inputs = (0..=MAX_INPUTS)
        .map(|n| DeclaredInput {
            name: format!("input{n}"),
            kind: InputKind::Octets,
            sha256: "0".repeat(64),
            bytes: Vec::new(),
        })
        .collect();
    assert_eq!(small.canonical_request_bytes().unwrap_err().code, "MX202");
}
