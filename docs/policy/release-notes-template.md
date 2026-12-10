# Release notes template (Proposed)

**Status:** Proposed · **Date:** 2026-11-14 · **Task:** P008-T06
Fill every section; write "none" rather than deleting one. the internal governance tool (`check-release-notes NOTES MANIFEST --manifest-sha256 DIGEST`) checks that every section exists, that the release id, manifest digest and open-blocker count are stated, that no target is labelled with the word `qualified` unless the manifest says so, and that no performance, safety or readiness wording appears without a qualified target. Replace the three `{{...}}` markers below; everything after the line of equals signs is the notes body.

==========

# Release notes: {{RELEASE_ID}}

## Release identity
- Release id: `{{RELEASE_ID}}`
- Manifest SHA-256: `{{MANIFEST_SHA256}}`
- Signing key id and role: (copy from the verification report)
- Source commit, language version and dependency lock digest: (copy from the manifest)

## What changed
One table row per component with its maturity label (`not_started`, `experimental`, `qualified`) taken from the task ledger, the change, and its evidence link. Describe behaviour, not aspirations.

## Compatibility and breaking changes
List each breaking change with the surface, the old and new version identifiers and the migration fixture. State plainly whether a change breaks compatibility because a soundness or security defect required it.

## Deprecations
Announced this release, removed this release, and the earliest removal of each pending deprecation.

## Support matrix
| Target | State | Tier | Limitations |
|---|---|---|---|
| (target id) | (unsupported or experimental, copied from the manifest) | (none assigned unless the sign-off record says otherwise) | (copy `known_limitations`) |

## Known limitations
Everything the manifest, the semantics audit divergences and the benchmark protocols list as open, in plain words.

## Open release blockers
Open release blockers declared by the manifest: {{OPEN_RELEASE_BLOCKERS}}. List the categories.

## Reproducibility
State the two-build comparison for each artifact (identical or the recorded difference), the environments that differed, and the environments that did not.

## Verification
How to verify: obtain the trust store through an independently authenticated channel, verify the detached signature, then every artifact digest, before installation. A key or checksum fetched beside the archive is not authentication.

## Install, upgrade and rollback
Commands for a scratch prefix, the upgrade chain requirement (`previous_release_id`), and the rollback command with its verification step.

## Evidence
Links to the private evidence summaries that were reviewed for export. No internal path or personal data.

## Not claimed
State what this release does not establish: performance, safety, language completeness, GPU or browser support beyond the table, supply-chain assurance beyond the recorded digests and signatures, and legal clearance.
