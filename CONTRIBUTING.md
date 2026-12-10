# Contributing

Khan is experimental. Outside contributions are not being accepted yet. They will be accepted only after the license and contribution terms in this repository are final and the repository owner has said so in writing. This file records the rules that will apply then.

## Sign-off (Developer Certificate of Origin 1.1)

Every contribution must carry a `Signed-off-by` trailer from its author. The trailer certifies the [Developer Certificate of Origin, version 1.1](https://developercertificate.org/). It is not a copyright assignment, not a contributor license agreement, and not a cryptographic signature. Add it with:

```sh
git commit --signoff
```

A trailer does not establish that you own copied material. Do not contribute code or text you did not write or do not have the right to submit under the license of the files you change.

A CI check that verifies the trailer across a contributed commit range is not yet configured. Until it exists, a maintainer checks sign-off by hand.

## Licenses

The license expression for each path is in `REUSE.toml`; the full texts are in `LICENSES/`. In short, code is `Apache-2.0 WITH LLVM-exception` and documentation prose is `CC-BY-4.0`, with code samples inside prose under the code license. Third-party files keep their own license and notices. Names, logos and artwork are not licensed by these files.

## AI-assisted contributions

A written policy for AI-assisted contributions (disclosure, provenance, human review and test expectations) is still to be decided. Until it is published, do not submit material produced mainly by a generative tool.

## Conduct and security

Participation is governed by the [Code of Conduct](CODE_OF_CONDUCT.md). Report security problems as described in [SECURITY.md](SECURITY.md), never in a public issue.
