//! Executable assertions for the deterministic budgets and recursion rules in
//! `docs/spec/inference.md`, `docs/spec/generics.md` and `docs/spec/effects.md`.
//! Every ceiling test pins the largest passing size and the exact diagnostic
//! one unit beyond it.

use khan::{
    ast::{Literal, Node, NodeKind},
    check::{LanguageProfile, check_with_profile},
    generics::{self, GenericLimits},
    modules::{self, ModuleLimits, ModuleSource},
    source::{Limits, Span},
};
use std::collections::BTreeMap;

fn row_effects(source: &str, limits: &Limits) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    let tokens = khan::lexer::lex(source, limits)?;
    let ast =
        khan::parser::parse_with_profile(&tokens, limits, LanguageProfile::RowEffectsExperiment0)?;
    check_with_profile(ast, limits, LanguageProfile::RowEffectsExperiment0)
}

fn code(result: Result<khan::CheckedProgram, khan::Diagnostic>) -> &'static str {
    match result {
        Ok(_) => "ok",
        Err(error) => error.code,
    }
}

/// Source/token/work/stack budgets raised far above their solver ceilings so the
/// solver's own clamp (not the lexical allowance) is the observed limit.
fn raised() -> Limits {
    Limits {
        max_source_bytes: 64 << 20,
        max_tokens: 4_000_000,
        max_steps: 100_000_000,
        max_functions: 4096,
        max_stack_items: 65_536,
        ..Limits::default()
    }
}

// ---- INFERENCE-017: element-type nodes = min(max_tokens, 262_144) -------------

/// `n_words` inferred words spreading `total` open-row `+` operations. Each `+`
/// consumes one fresh element variable and each word one more; the solver arena
/// starts with the six canonical type nodes.
fn plus_words(n_words: usize, total: usize) -> String {
    let per = total / n_words;
    let mut extra = total % n_words;
    let mut source = String::new();
    for index in 0..n_words {
        let count = per + usize::from(extra > 0);
        extra = extra.saturating_sub(1);
        source.push_str(&format!(
            "word w{index} infer {{ {} }} ",
            "+ ".repeat(count)
        ));
    }
    source.push_str("fn main() effects [] {}");
    source
}

#[test]
fn element_type_node_budget_is_min_of_tokens_and_262144_with_six_canonical_nodes() {
    // Arena nodes = 6 canonical + 7 words + pluses, capped at 262,144, so with
    // seven words 262,131 operations still fit. The words are unresolved numeric
    // rows (I901: ask for an annotation) which is reached only after the
    // allowance was respected; one more operation exhausts it (I900).
    let words = 7;
    for max_tokens in [4_000_000usize, 1_048_576] {
        let limits = Limits {
            max_tokens,
            ..raised()
        };
        assert_eq!(
            code(row_effects(
                &plus_words(words, 262_144 - 6 - words),
                &limits
            )),
            "I901",
            "262,131 ops fit under max_tokens {max_tokens}"
        );
        let error = row_effects(&plus_words(words, 262_132), &limits).unwrap_err();
        assert_eq!(
            error.code, "I900",
            "262,132 ops exceed the allowance: {}",
            error.message
        );
        assert!(
            error
                .message
                .starts_with("inference type-variable limit exceeded"),
            "{}",
            error.message
        );
    }
}

// ---- INFERENCE-018: stack suffix length = min(max_stack_items, 65_536) --------

fn open_row_word(operations: usize) -> String {
    format!(
        "word w infer {{ {} }} fn main() effects [] {{}}",
        "+ ".repeat(operations)
    )
}

#[test]
fn stack_suffix_budget_is_min_of_max_stack_items_and_65536() {
    // k pluses need a (k+1)-element input suffix. Within the budget the word is
    // merely unresolved (I901); one more element exceeds the stack budget.
    for (max_stack_items, fits) in [(1_000_000usize, 65_535usize), (65_536, 65_535), (100, 99)] {
        let limits = Limits {
            max_stack_items,
            ..raised()
        };
        assert_eq!(
            code(row_effects(&open_row_word(fits), &limits)),
            "I901",
            "{max_stack_items}: {fits}"
        );
        let error = row_effects(&open_row_word(fits + 1), &limits).unwrap_err();
        assert_eq!(error.code, "E0200", "{max_stack_items}: {}", error.message);
        assert!(
            error.message.starts_with("operand stack limit exceeded"),
            "{}",
            error.message
        );
    }
}

// ---- INFERENCE-019 / 021: nesting ceilings ----------------------------------

fn nested_ast(depth: usize) -> khan::ast::Program {
    let limits = Limits::default();
    let tokens = khan::lexer::lex("fn main() { }", &limits).unwrap();
    let mut program = khan::parser::parse(&tokens, &limits).unwrap();
    let mut body = Vec::new();
    for _ in 0..depth {
        body = vec![
            Node {
                kind: NodeKind::Push(Literal::Bool(true)),
                span: Span::default(),
            },
            Node {
                kind: NodeKind::If {
                    then_body: body,
                    else_body: Vec::new(),
                },
                span: Span::default(),
            },
        ];
    }
    program.functions[0].body = body;
    program
}

#[test]
fn source_checker_nesting_is_min_of_max_depth_and_256() {
    // The parser enforces the same hard ceiling, so deep blocks are built
    // directly as an AST. The checker rejects at its own ceiling with E0200.
    for (max_depth, fits) in [(1000usize, 255usize), (100, 99)] {
        let limits = Limits {
            max_depth,
            ..raised()
        };
        assert!(
            khan::check::check(nested_ast(fits), &limits).is_ok(),
            "{max_depth}: {fits}"
        );
        let error = khan::check::check(nested_ast(fits + 1), &limits)
            .err()
            .unwrap();
        assert_eq!(error.code, "E0200", "{max_depth}");
        assert!(
            error
                .message
                .starts_with("checker nesting limit exceeded; "),
            "{}",
            error.message
        );
    }
    // The text parser applies the same 256-level hard ceiling (E0104).
    let deep = |k: usize| {
        format!(
            "fn main() {{ {}{} }}",
            "true if { ".repeat(k),
            "} ".repeat(k)
        )
    };
    let limits = Limits {
        max_depth: 1000,
        ..raised()
    };
    assert!(khan::compile_with_limits(&deep(255), &limits).is_ok());
    assert_eq!(
        khan::compile_with_limits(&deep(256), &limits)
            .unwrap_err()
            .code,
        "E0104"
    );
}

#[test]
fn frontend_effect_nesting_is_min_of_max_depth_and_128() {
    let nest = |k: usize| {
        format!(
            "fn main() effects [] {{ {}{} }}",
            "true if { ".repeat(k),
            "} ".repeat(k)
        )
    };
    let limits = Limits {
        max_depth: 1000,
        ..raised()
    };
    assert_eq!(code(row_effects(&nest(128), &limits)), "ok");
    let error = row_effects(&nest(129), &limits).unwrap_err();
    assert_eq!(error.code, "EF900");
    assert!(
        error
            .message
            .starts_with("effect source nesting exhausted; "),
        "{}",
        error.message
    );
    // The same effect ceiling applies to elaborated generic programs.
    let generic = |k: usize| generics::compile(&nest(k), &limits, &GenericLimits::default());
    assert!(generic(128).is_ok());
    assert_eq!(generic(129).unwrap_err().code, "EF900");
}

// ---- INFERENCE-020: recursive SCC size 128 ----------------------------------

fn cycle(length: usize, effects: bool) -> String {
    let mut source = String::new();
    for index in 0..length {
        let next = (index + 1) % length;
        let clause = if effects {
            " effects [nontermination-possible]"
        } else {
            ""
        };
        source.push_str(&format!(
            "fn g{index}(x i64) -> i64{clause} {{ x g{next} }} "
        ));
    }
    source.push_str(if effects {
        "fn main() effects [] {}"
    } else {
        "fn main() {}"
    });
    source
}

#[test]
fn recursive_scc_size_is_capped_at_128_members() {
    // Legacy profile: the cycle of exactly 128 explicit functions is admitted,
    // 129 is exhausted (E0200), never reported as ill-typed.
    assert!(khan::compile(&cycle(128, false)).is_ok());
    let error = khan::compile(&cycle(129, false)).err().unwrap();
    assert_eq!(error.code, "E0200");
    assert!(
        error
            .message
            .starts_with("recursive component limit exceeded; "),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("`g"),
        "names a cycle member: {}",
        error.message
    );
    // Inference profile reports the solver's resource code.
    assert_eq!(
        code(row_effects(&cycle(128, true), &Limits::default())),
        "ok"
    );
    let error = row_effects(&cycle(129, true), &Limits::default()).unwrap_err();
    assert_eq!(error.code, "I900");
    assert!(
        error
            .message
            .starts_with("recursive component limit exceeded; "),
        "{}",
        error.message
    );
    assert!(
        error.message.contains("`g"),
        "names a cycle member: {}",
        error.message
    );
}

// ---- INFERENCE-012: infinite stack equations are rejected -------------------

#[test]
fn growing_stack_equations_are_rejected_instead_of_growing_a_row() {
    for (source, expected) in [
        // a loop body that grows the stack would need S = S x
        (
            "word w infer { while { true } { 1 } } fn main() effects [] {}",
            "E0208",
        ),
        (
            "word w infer { while { true } { dup } } fn main() effects [] {}",
            "E0208",
        ),
        // a branch that disagrees on the row can never join
        (
            "word w infer { true if { dup } else { } } fn main() effects [] {}",
            "E0207",
        ),
        // a recursive inferred word needs a declared interface (I903)
        ("word w infer { dup w } fn main() effects [] {}", "I903"),
    ] {
        let error = row_effects(source, &Limits::default())
            .err()
            .unwrap_or_else(|| panic!("{source}"));
        assert_eq!(error.code, expected, "{source}: {}", error.message);
    }
}

// ---- GENERICS-021 / GENERICS-022: G005 changing-key recursion -------------------

fn generic_profile(
    source: &str,
    profile: LanguageProfile,
) -> Result<khan::CheckedProgram, khan::Diagnostic> {
    khan::compile_with_profile(source, &Limits::default(), profile)
}

#[test]
fn recursive_reentry_must_restore_the_symbolic_argument_tuple() {
    let annotated =
        |source: &str| generic_profile(source, LanguageProfile::AnnotatedGenericsExperiment0);
    let nt = "effects [nontermination-possible]";
    // A[T] -> B[T] -> A[i64]: mixed three-step path
    let mixed = format!(
        "word a generic [T] where [T Copy] [--] {nt} {{ generic.call b [T] }} word b generic [T] where [T Copy] [--] {nt} {{ generic.call c [T] }} word c generic [T] where [T Copy] [--] {nt} {{ generic.call a [i64] }} fn main() effects [] {{}}"
    );
    let error = annotated(&mixed).err().unwrap();
    assert_eq!(error.code, "G005", "{error:?}");
    assert_eq!(
        error.message,
        "a: recursive generic call changes its argument tuple"
    );
    // Direct permutation A[T,U] -> A[U,T] is rejected universally.
    let swap = format!(
        "word d generic [T U] where [T Copy U Copy] [--] {nt} {{ generic.call d [U T] }} fn main() effects [] {{}}"
    );
    assert_eq!(annotated(&swap).err().unwrap().code, "G005");
    // A[T,U] -> B[T,U]... where B returns to A with a permuted tuple.
    let pair = format!(
        "word a generic [T U] where [T Copy U Copy] [--] {nt} {{ generic.call b [U T] }} word b generic [T U] where [T Copy U Copy] [--] {nt} {{ generic.call a [T U] }} fn main() effects [] {{}}"
    );
    assert_eq!(annotated(&pair).err().unwrap().code, "G005");
    // Allowed: A[T] -> A[T], and A[T,U] -> B[U,T] -> A[T,U] (composition restores it).
    assert!(annotated(&format!("word a generic [T] where [T Copy] [--] {nt} {{ generic.call a [T] }} fn main() effects [] {{}}")).is_ok());
    let restored = format!(
        "word a generic [T U] where [T Copy U Copy] [--] {nt} {{ generic.call b [U T] }} word b generic [T U] where [T Copy U Copy] [--] {nt} {{ generic.call a [U T] }} fn main() effects [] {{}}"
    );
    assert!(
        annotated(&restored).is_ok(),
        "{:?}",
        annotated(&restored).err()
    );
    // Data profile: A[T] -> A[Box[T]] grows the nested application.
    let growing = format!(
        "record Box generic [T] where [T Copy] {{ value T }} word a generic [T] where [T Copy] [--] {nt} {{ generic.call a [Box[T]] }} fn main() effects [] {{}}"
    );
    let error = generic_profile(&growing, LanguageProfile::DataTypesExperiment0)
        .err()
        .unwrap();
    assert_eq!(error.code, "G005", "{error:?}");
}

// ---- GENERICS-030: zero limits ------------------------------------------------

#[test]
fn every_requested_generic_limit_must_be_positive() {
    let source =
        "word id generic [T] where [T Copy] [T -- T] effects [] {} fn main() effects [] {}";
    assert!(generics::compile(source, &Limits::default(), &GenericLimits::default()).is_ok());
    type LimitField = (&'static str, fn(&mut GenericLimits));
    let fields: [LimitField; 7] = [
        ("max_parameters", |l| l.max_parameters = 0),
        ("max_instances_per_declaration", |l| {
            l.max_instances_per_declaration = 0
        }),
        ("max_instances", |l| l.max_instances = 0),
        ("max_depth", |l| l.max_depth = 0),
        ("max_specialized_nodes", |l| l.max_specialized_nodes = 0),
        ("max_work", |l| l.max_work = 0),
        ("max_metadata_bytes", |l| l.max_metadata_bytes = 0),
    ];
    for (name, zero) in fields {
        let mut limits = GenericLimits::default();
        zero(&mut limits);
        let error = generics::compile(source, &Limits::default(), &limits)
            .err()
            .unwrap_or_else(|| panic!("{name}"));
        assert_eq!(error.code, "G900", "{name}");
        assert_eq!(error.message, "generic limits must be positive", "{name}");
    }
}

// ---- GENERICS-031: declaration / function / interface / traversal ceilings -----

#[test]
fn generic_source_and_interface_ceilings_pin_their_exact_boundaries() {
    // Source declarations obey min(max_functions, 4096) even with max_functions raised.
    let declarations = |n: usize| {
        let mut source = String::new();
        for index in 0..n - 1 {
            source.push_str(&format!("fn fn_{index}() effects [] {{}} "));
        }
        source.push_str("fn main() effects [] {}");
        source
    };
    let limits = Limits {
        max_functions: 10_000,
        max_tokens: 4_000_000,
        ..raised()
    };
    let g = GenericLimits::default();
    assert!(generics::compile(&declarations(4096), &limits, &g).is_ok());
    let error = generics::compile(&declarations(4097), &limits, &g)
        .err()
        .unwrap();
    assert_eq!(
        (error.code, error.message.as_str()),
        ("G900", "generic declaration budget exceeded")
    );
    // Elaborated functions obey max_functions: main plus two instances needs 3.
    let two_instances = "word duplicate generic [T] where [T Copy] [T -- T T] effects [] { dup } fn main() effects [] { 1 generic.call duplicate [i64] drop drop true generic.call duplicate [bool] drop drop }";
    let functions = |max_functions: usize| {
        generics::compile(
            two_instances,
            &Limits {
                max_functions,
                ..Limits::default()
            },
            &g,
        )
    };
    assert_eq!(functions(3).unwrap().program().functions.len(), 3);
    let error = functions(2).err().unwrap();
    assert_eq!(
        (error.code, error.message.as_str()),
        ("G900", "elaborated function budget exhausted")
    );
    // Interface lengths obey min(max_stack_items, 65_536).
    let allowance = GenericLimits {
        max_metadata_bytes: 16_777_216,
        max_work: 10_000_000,
        max_specialized_nodes: 1_000_000,
        ..GenericLimits::default()
    };
    let interface = |n: usize| {
        format!(
            "word w generic [T] where [T Copy] [{}--] effects [] {{ {} }} fn main() effects [] {{}}",
            "T ".repeat(n),
            "drop ".repeat(n)
        )
    };
    let wide = Limits {
        max_stack_items: 100_000,
        ..raised()
    };
    assert!(generics::compile(&interface(65_536), &wide, &allowance).is_ok());
    let error = generics::compile(&interface(65_537), &wide, &allowance)
        .err()
        .unwrap();
    assert_eq!(
        (error.code, error.message.as_str()),
        ("G900", "generic interface budget exceeded")
    );
    let narrow = Limits {
        max_stack_items: 8,
        ..Limits::default()
    };
    assert!(generics::compile(&interface(8), &narrow, &g).is_ok());
    assert_eq!(
        generics::compile(&interface(9), &narrow, &g)
            .err()
            .unwrap()
            .code,
        "G900"
    );
}

// ---- GENERICS-026: constructor source identity ---------------------------------

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[test]
fn data_constructor_identity_binds_text_digest_and_sorted_final_instance_hashes() {
    use sha2::{Digest, Sha256};
    // Two sources create the same two ground instances in opposite order; the
    // domain-separated v1 digest sorts the instance hashes so that the final
    // bytes are computed from the sorted set, never from creation order.
    let a = "record Box generic [T] where [T Copy] { value T } word box generic [T] where [T Copy] [T -- Box[T]] effects [] { record.new Box[T] } fn main() effects [] { 1 generic.call box [i64] drop true generic.call box [bool] drop }";
    let b = "record Box generic [T] where [T Copy] { value T } word box generic [T] where [T Copy] [T -- Box[T]] effects [] { record.new Box[T] } fn main() effects [] { true generic.call box [bool] drop 1 generic.call box [i64] drop }";
    let mut digests = Vec::new();
    for source in [a, b] {
        let checked = generic_profile(source, LanguageProfile::DataTypesExperiment0).unwrap();
        let identity = checked.generics().unwrap().source_identity();
        let context = checked.type_context();
        let mut hashes = Vec::new();
        for index in 0..context.len() {
            let ty = khan::ast::Type::Defined(index);
            if let Ok(khan::type_context::TypeDefinition::Record { .. }) = context.definition_of(ty)
            {
                hashes.push(context.hash_of(ty).unwrap());
            }
        }
        assert_eq!(hashes.len(), 2, "Box[i64] and Box[bool]");
        hashes.sort_unstable();
        let base = khan::digest::sha256_hex(source.as_bytes());
        assert_eq!(
            checked.generics().unwrap().source_sha256(),
            base,
            "original text hash stays exact"
        );
        let mut hasher = Sha256::new();
        hasher.update(b"khan-data-constructor-source-identity\0v1\0");
        hasher.update((base.len() as u64).to_le_bytes());
        hasher.update(base.as_bytes());
        hasher.update((hashes.len() as u64).to_le_bytes());
        for hash in &hashes {
            hasher.update(hash);
        }
        assert_eq!(
            identity.semantic_sha256(),
            hex(&hasher.finalize()),
            "{source}"
        );
        assert_ne!(
            identity.semantic_sha256(),
            base,
            "domain separation: never the bare text hash"
        );
        digests.push(identity.semantic_sha256().to_owned());
    }
    assert_ne!(
        digests[0], digests[1],
        "the digest still binds the exact original text"
    );
    // Non-Data identity bytes are unchanged: the plain text hash.
    let plain = "word id generic [T] where [T Copy] [T -- T] effects [] {} fn main() effects [] {}";
    let checked = generic_profile(plain, LanguageProfile::AnnotatedGenericsExperiment0).unwrap();
    assert_eq!(
        checked
            .generics()
            .unwrap()
            .source_identity()
            .semantic_sha256(),
        khan::digest::sha256_hex(plain.as_bytes())
    );
}

#[test]
fn data_module_identity_is_domain_bound_and_sensitive_to_ground_instances() {
    let unit = |id: &str, name: &str, text: &str, routes: &[(&str, &str)]| ModuleSource {
        id: id.into(),
        name: name.into(),
        text: text.into(),
        imports: routes
            .iter()
            .map(|(p, i)| ((*p).into(), (*i).into()))
            .collect::<BTreeMap<_, _>>(),
    };
    let limits = ModuleLimits {
        language_profile: LanguageProfile::DataTypesExperiment0,
        ..Default::default()
    };
    let dep = "module dep; pub record Box generic [T] where [T Copy] {pub value T} pub word box generic [T] where [T Copy] [T -- Box[T]] effects [] {record.new Box[T]}";
    let build = |app: &str| {
        modules::compile_package(
            "a",
            &[
                unit("a", "app", app, &[("dep", "b")]),
                unit("b", "dep", dep, &[]),
            ],
            &limits,
        )
        .unwrap()
    };
    let one =
        build("module app; use dep as d; fn main() effects [] {1 generic.call d.box [i64] drop}");
    let two = build(
        "module app; use dep as d; fn main() effects [] {1 generic.call d.box [i64] drop true generic.call d.box [bool] drop}",
    );
    let identity = |package: &khan::modules::CheckedPackage| {
        let provenance = package.program().generics().unwrap();
        (
            provenance.source_identity().semantic_sha256().to_owned(),
            provenance.source_sha256().to_owned(),
        )
    };
    let (one_semantic, one_text) = identity(&one);
    let (two_semantic, two_text) = identity(&two);
    assert_eq!(one_semantic.len(), 64);
    assert_ne!(
        one_semantic, one_text,
        "the bound v1 digest is not the root text hash"
    );
    assert_ne!(two_semantic, two_text);
    assert_ne!(one_semantic, two_semantic);
    // Rebuilding the identical graph reproduces the identical digest.
    let again =
        build("module app; use dep as d; fn main() effects [] {1 generic.call d.box [i64] drop}");
    assert_eq!(identity(&again).0, one_semantic);
}

// ---- EFFECTS-003: imported calls retain declared interface bounds --------------

#[test]
fn imported_calls_keep_their_declared_effect_bound_regardless_of_body_or_specialization() {
    let unit = |id: &str, text: &str, routes: &[(&str, &str)]| ModuleSource {
        id: id.into(),
        name: id.into(),
        text: text.into(),
        imports: routes
            .iter()
            .map(|(p, i)| ((*p).into(), (*i).into()))
            .collect::<BTreeMap<_, _>>(),
    };
    let limits = ModuleLimits {
        language_profile: LanguageProfile::AnnotatedGenericsExperiment0,
        ..Default::default()
    };
    let build = |caller: &str, callee: &str| {
        let app = format!("module app; use lib as m; {caller} fn main() effects [] {{}}");
        let lib = format!("module lib; {callee}");
        modules::compile_package(
            "app",
            &[unit("app", &app, &[("lib", "lib")]), unit("lib", &lib, &[])],
            &limits,
        )
        .map(|_| ())
        .map_err(|error| (error.diagnostic.code, error.diagnostic.message))
    };
    // A callee that declares [trap host-io] widens its caller whether or not its
    // body performs the operations: the published bound is what callers see.
    for body in ["7 println", ""] {
        let callee = format!("pub fn work() effects [trap host-io] {{ {body} }}");
        let narrow = build("pub fn caller() effects [] { m.work }", &callee);
        assert_eq!(
            narrow,
            Err((
                "EF002",
                "caller body effects exceed its declared upper bound".into()
            )),
            "{body}"
        );
        assert_eq!(
            build("pub fn caller() effects [trap host-io] { m.work }", &callee),
            Ok(())
        );
    }
    // An exact empty bound does not widen anything.
    assert_eq!(
        build(
            "pub fn caller() effects [] { m.work }",
            "pub fn work() effects [] {}"
        ),
        Ok(())
    );
    // Specialization does not narrow a published template bound either.
    let template = "pub word id generic [T] where [T Copy] [T -- T] effects [trap] {}";
    assert_eq!(
        build(
            "pub fn caller() effects [] { 1 generic.call m.id [i64] drop }",
            template
        ),
        Err((
            "EF002",
            "caller body effects exceed its declared upper bound".into()
        ))
    );
    assert_eq!(
        build(
            "pub fn caller() effects [trap] { 1 generic.call m.id [i64] drop }",
            template
        ),
        Ok(())
    );
}
