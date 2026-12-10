//! Generator self-checks: determinism and checker acceptance. No execution.
#[path = "common/differential_gen.rs"]
mod differential_gen;
#[path = "common/differential_routes.rs"]
mod differential_routes;
use differential_gen::*;

#[test]
fn generator_is_deterministic_and_every_program_passes_the_real_checker() {
    for family in [Family::Scalar, Family::Buffer, Family::Record] {
        for seed in 0..400u64 {
            let a = generate(family, seed).render();
            let b = generate(family, seed).render();
            assert_eq!(
                a.source, b.source,
                "{family:?} seed {seed} is not deterministic"
            );
            if let Err(d) = differential_routes::compile(&a.source, family) {
                panic!(
                    "{family:?} seed {seed} rejected by checker: {d}\n{}",
                    a.source
                );
            }
        }
    }
}
