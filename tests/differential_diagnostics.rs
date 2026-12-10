//! Diagnostics over mutated generator output must map to original spans, and
//! the reducer must shrink a real reference trap to a small checked program.
//! Front-end only plus the reference evaluator; no toolchain is needed.
#[path = "common/differential_gen.rs"]
mod differential_gen;
#[path = "common/differential_routes.rs"]
mod differential_routes;
use differential_gen::*;
use differential_routes::*;
use khan::{lexer::TokenKind, source::Limits};

struct Decl {
    start: usize,
    end: usize,
}
struct Tok {
    start: usize,
    end: usize,
    atom: Option<String>,
    /// Inside the braces of a `fn`/`word` body.
    body: bool,
}

fn tokens(source: &str) -> (Vec<Tok>, Vec<Decl>) {
    let raw = khan::lexer::lex(source, &Limits::default()).unwrap();
    let mut toks = Vec::new();
    let mut decls = Vec::new();
    let mut depth = 0usize;
    let mut decl_start = None;
    let mut in_fn = false;
    for t in &raw {
        match &t.kind {
            TokenKind::LBrace => {
                depth += 1;
                toks.push(Tok {
                    start: t.span.start,
                    end: t.span.end,
                    atom: None,
                    body: false,
                });
            }
            TokenKind::RBrace => {
                depth -= 1;
                toks.push(Tok {
                    start: t.span.start,
                    end: t.span.end,
                    atom: None,
                    body: false,
                });
                if depth == 0 {
                    decls.push(Decl {
                        start: decl_start.take().unwrap(),
                        end: t.span.end,
                    });
                    in_fn = false;
                }
            }
            kind => {
                let atom = if let TokenKind::Atom(a) = kind {
                    Some(a.clone())
                } else {
                    None
                };
                if depth == 0 && decl_start.is_none() {
                    decl_start = Some(t.span.start);
                    in_fn = matches!(atom.as_deref(), Some("fn" | "word"));
                }
                toks.push(Tok {
                    start: t.span.start,
                    end: t.span.end,
                    atom,
                    body: depth >= 1 && in_fn,
                });
            }
        }
    }
    (toks, decls)
}

fn splice(source: &str, start: usize, end: usize, with: &str) -> String {
    format!("{}{with}{}", &source[..start], &source[end..])
}

#[test]
fn every_diagnostic_over_mutated_programs_maps_to_an_original_span() {
    let mut precise = [0usize; 3];
    let mut localised = 0usize;
    let mut accepted = 0usize;
    for family in [Family::Scalar, Family::Buffer, Family::Record] {
        for seed in 0..60u64 {
            let source = generate(family, seed).render().source;
            let (toks, _) = tokens(&source);
            let body: Vec<(usize, &Tok)> = toks
                .iter()
                .enumerate()
                .filter(|(_, t)| t.body && t.atom.is_some())
                .collect();
            let mut rng = Rng::new(seed.wrapping_mul(0x9E37) ^ family as u64);
            for _ in 0..12 {
                let (at, t) = body[rng.below(body.len())];
                // Replacing a binding's name makes its *later* uses unknown instead.
                let names_binding = at > 0 && toks[at - 1].atom.as_deref() == Some("let");
                let text = &source[t.start..t.end];
                let kind = rng.below(5);
                let mutated = match kind {
                    // non-ASCII character at a known offset
                    0 => splice(&source, t.start, t.start, "é "),
                    // overflowing integer literal in place of one body atom
                    1 => splice(&source, t.start, t.end, "99999999999999999999"),
                    // unknown word in place of one body atom
                    2 => splice(&source, t.start, t.end, "zz_unknown"),
                    // delete the atom
                    3 => splice(&source, t.start, t.end, ""),
                    // duplicate the atom
                    _ => splice(&source, t.end, t.end, &format!(" {text}")),
                };
                match compile(&mutated, family) {
                    Ok(_) => accepted += 1,
                    Err(d) => {
                        let ok = d.span.start <= d.span.end && d.span.end <= mutated.len();
                        assert!(
                            ok,
                            "{family:?} seed {seed}: span {:?} outside {} bytes: {d}",
                            d.span,
                            mutated.len()
                        );
                        assert!(
                            mutated.is_char_boundary(d.span.start)
                                && mutated.is_char_boundary(d.span.end)
                        );
                        match kind {
                            0 => {
                                assert_eq!(
                                    (d.code, d.span.start, d.span.end),
                                    ("E0002", t.start, t.start + 2),
                                    "{d}\n{mutated}"
                                );
                                precise[0] += 1;
                            }
                            1 if d.code == "E0105" && !names_binding => {
                                assert_eq!(
                                    (d.span.start, d.span.end),
                                    (t.start, t.start + 20),
                                    "{d}"
                                );
                                precise[1] += 1;
                            }
                            2 if d.code == "E0203" && !names_binding => {
                                assert_eq!(
                                    (d.span.start, d.span.end),
                                    (t.start, t.start + 10),
                                    "{d}"
                                );
                                precise[2] += 1;
                            }
                            _ => {}
                        }
                        // Body-only mutations cannot change a signature, so a
                        // diagnostic must stay inside the mutated declaration
                        // (or be a whole-program budget error).
                        if d.span.end - d.span.start < mutated.len() / 2 {
                            let (_, decls) = match khan::lexer::lex(&mutated, &Limits::default()) {
                                Ok(_) => tokens(&mutated),
                                Err(_) => continue,
                            };
                            let decl = decls
                                .iter()
                                .find(|decl| decl.start <= t.start && t.start <= decl.end)
                                .unwrap_or_else(|| {
                                    panic!("no enclosing declaration for {}", t.start)
                                });
                            assert!(
                                decl.start <= d.span.start && d.span.end <= decl.end,
                                "{family:?} seed {seed}: {d} escapes declaration {}..{}\n{mutated}",
                                decl.start,
                                decl.end
                            );
                            localised += 1;
                        }
                    }
                }
            }
        }
    }
    assert!(
        precise.iter().all(|n| *n >= 30),
        "precise mutation coverage {precise:?}"
    );
    assert!(
        localised >= 300,
        "{localised} localised diagnostics, {accepted} accepted mutants"
    );
}

#[test]
fn reducer_shrinks_a_real_reference_trap_to_a_small_checked_program() {
    let mut reduced_any = 0;
    for seed in 0..80u64 {
        let program = generate(Family::Scalar, seed);
        let Ok(first) = evaluate(&program, Some(&[]), false) else {
            continue;
        };
        let Outcome::Ran {
            trap: Some(code), ..
        } = &first.reference
        else {
            continue;
        };
        if code != "R001" && code != "R003" {
            continue;
        }
        let code = code.clone();
        let reduced = reduce(program.clone(), 400, |candidate| {
            evaluate(candidate, Some(&[]), false).is_ok_and(
                |e| matches!(&e.reference, Outcome::Ran { trap: Some(c), .. } if *c == code),
            )
        });
        let evaluation = evaluate(&reduced, Some(&[]), false).unwrap();
        assert!(matches!(&evaluation.reference, Outcome::Ran { trap: Some(c), .. } if *c == code));
        assert!(compile(&evaluation.rendered.source, Family::Scalar).is_ok());
        assert!(
            reduced.size() * 3 < program.size() && reduced.size() < 220,
            "seed {seed}: {} -> {} bytes\n{}",
            program.size(),
            reduced.size(),
            evaluation.rendered.source
        );
        reduced_any += 1;
        if reduced_any == 4 {
            break;
        }
    }
    assert!(
        reduced_any >= 3,
        "only {reduced_any} trapping programs were reduced"
    );
}

#[test]
fn source_map_assertions_reject_a_trap_attributed_to_the_wrong_span() {
    // Negative control: the same checks that pass on a real trap must fail when
    // the recorded trap-token spans are displaced or the JIT span disagrees.
    let mut verified = 0;
    for seed in 0..120u64 {
        let program = generate(Family::Scalar, seed);
        let rendered = program.render();
        let checked = compile(&rendered.source, Family::Scalar).unwrap();
        let reference = run_reference(&checked);
        let Some(d) = &reference.diagnostic else {
            continue;
        };
        if d.code == "R012" {
            continue;
        }
        let (checks, failures) = source_map_checks(
            &rendered,
            &checked,
            &reference,
            Some(d.span),
            Family::Scalar,
        );
        assert!(
            checks > 0 && failures.is_empty(),
            "seed {seed}: genuine trap rejected: {failures:?}"
        );
        let mut shifted = rendered.clone();
        for site in &mut shifted.sites {
            site.start += 1;
            site.end += 1;
        }
        let (_, failures) =
            source_map_checks(&shifted, &checked, &reference, Some(d.span), Family::Scalar);
        assert!(
            !failures.is_empty(),
            "seed {seed}: displaced trap sites were accepted"
        );
        let wrong = khan::Span::new(d.span.start + 1, d.span.end + 1);
        let (_, failures) =
            source_map_checks(&rendered, &checked, &reference, Some(wrong), Family::Scalar);
        assert!(
            !failures.is_empty(),
            "seed {seed}: a displaced JIT span was accepted"
        );
        verified += 1;
        if verified == 6 {
            return;
        }
    }
    panic!("only {verified} trapping scalar programs found");
}
