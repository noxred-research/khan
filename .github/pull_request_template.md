## What and why

<!-- One paragraph: the change and the reason. Link the issue it closes. -->

## How it was verified

<!-- Exact commands and their result, e.g. `cargo test --locked --test spec_grammar`. -->

## Checklist

- [ ] I have read [CONTRIBUTING.md](https://github.com/noxred-research/khan/blob/main/CONTRIBUTING.md) and agree to the [Code of Conduct](https://github.com/noxred-research/khan/blob/main/CODE_OF_CONDUCT.md)
- [ ] Every commit carries a `Signed-off-by` trailer (`git commit --signoff`)
- [ ] `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings` and the affected tests pass
- [ ] Specification, grammar and tests are changed together when language behavior changes
- [ ] Recorded evidence, receipts and pins are regenerated with the repository tools, never edited by hand
- [ ] No credentials, personal data, absolute host paths, hostnames or machine identifiers in code, tests, fixtures or receipts
- [ ] The change does not widen compiler, macro, package, browser or runtime authority, or the change is called out above with its tests
