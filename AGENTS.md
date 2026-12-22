# Agent instructions

This file is the single source of truth for coding agents working in
`3K1-Labs/latch-contracts`, including local Claude Code and cloud agents.
`CLAUDE.md` only points here.

Read this file before changing anything. Prefer the commands and paths in
this repo over memory. When this file and an older README or CONTRIBUTING
layout disagree, trust `Cargo.toml`, `.github/workflows/`, and the crate
directories on disk.

## Repository overview

Latch Soroban smart-account contracts for the Latch auth layer. Accounts are
programmable wallets: multi-signer, multi-policy authorization instead of a
single private key. The system is built on the OpenZeppelin Stellar Contracts
smart-account framework.

This repository holds:

- the smart account (`latch-smart-account/`)
- the account factory (`account-factory/`)
- signature verifiers (`latch-verifiers/`)
- authorization policies (`policies/`)
- a permissioned fee forwarder (`fee-forwarder/`)
- user-deployed templates (`templates/`)
- demo/reference code that is not shipped (`demo/`)

Product overview, contract roles, and deployment order live in `README.md`.
Factory behavior is specified in `docs/factory-spec.md` and
`account-factory/README.md`. Security reports go through `SECURITY.md`, not a
public issue.

## Workspace layout

The root `Cargo.toml` is one Cargo workspace: shared `Cargo.lock`, pinned
OpenZeppelin crates at `=0.7.3`, and `soroban-sdk` `26.1.0`. Build and test
one crate at a time with `--package <name>` from the repo root, or by
changing into that crate directory. Package names do not always match
directory names. `latch-smart-account/` is package `smart-account`.

Workspace members:

```
latch-smart-account/                          package smart-account
account-factory/contracts/factory-contract/   package factory-contract
account-factory/contracts/dummy-account/      test fixture
account-factory/contracts/dummy-singleton/    test fixture
latch-verifiers/ed25519-verifier/
latch-verifiers/p256-verifier/
latch-verifiers/webauthn-verifier/
policies/threshold-policy/
policies/weighted-threshold-policy/
policies/session-policy/
policies/parameter-scoped-policy/
policies/spending-limit-policy/
policies/multi-token-spending-limit-policy/
policies/recipient-allowlist-policy/
demo/modified-ed25519-verifier/               reference only, not shipped
fee-forwarder/
templates/timelock-vault/
templates/vesting-schedule/
```

`latch-verifiers/mldsa-verifier/` is excluded from the root workspace. It is
its own workspace on `soroban-sdk` 30, with its own committed `Cargo.lock`.
Run its format, clippy, test, and WASM build from that directory.

Other tracked paths agents use:

- `docs/` — audit scope, threat model, factory spec, test evidence, and
  deployment records (`docs/BUILD.md` records live hashes; it is not the
  build how-to)
- `deployments/` — archived WASM artifacts for recorded deployments
- `.github/workflows/rust.yml` — format, clippy, native build/test, WASM
  build
- `.github/workflows/typos.yml` — spelling check on pull requests
- `_typos.toml` — typos allowlist
- `CONTRIBUTING.md` — issue-first workflow and the local checklist
- `.claude/commands/code-quality.md` — Rust conventions checklist

## Audit freeze and safety

`audit-v1` is frozen for the OtterSec audit. The tag currently peels to the
`main` commit that merged the ML-DSA-65 scope swap. `docs/AUDIT_SCOPE.md`
is the scope statement: nothing else lands on `main` between that tag and
the audit report except fixes for audit findings.

Until a maintainer gives explicit approval:

- Do not modify audited contracts, their specs, or the `audit-v1` tag.
- Do not retag, force-move, or delete `audit-v1`.
- Do not push directly to `main`.
- Do not merge pull requests. Open a PR and wait for review.

In-scope crates are listed in `docs/AUDIT_SCOPE.md`. Out of scope includes
`demo/modified-ed25519-verifier`, the factory dummy crates, and open PRs
that add new contracts held until after the audit snapshot.

Work on a feature branch. Open a pull request against `main`. A maintainer
reviews and merges.

## Build, format, clippy, and test

Prerequisites used by this repo: Rust, and Stellar CLI. `CONTRIBUTING.md`
asks for stellar-cli v25.2.0+. Audit-candidate hashes and CI use
stellar-cli 30.0.1 (`.github/workflows/rust.yml`, `docs/BUILD.md`). The
ML-DSA verifier needs stellar-cli 30+ (`latch-verifiers/mldsa-verifier-spec.md`).

`rustfmt.toml` sets `unstable_features = true`, so format uses nightly.
CI pins `nightly-2026-07-09` for the root workspace format check.

Root workspace, from the repo root unless noted:

```bash
# Format check for the whole workspace (cwd does not matter)
cargo +nightly fmt --all -- --check
# CI equivalent:
cargo +nightly-2026-07-09 fmt --all -- --check

# Per crate: cd into the crate, or pass --package <name> from the root
cargo clippy --all-targets --all-features -- -D warnings
cargo test
cargo build
cargo doc --no-deps

# WASM: must go through the Stellar CLI. A plain
# cargo build --target wasm32v1-none fails because soroban-sdk's
# experimental_spec_shaking_v2 feature requires stellar contract build.
stellar contract build
stellar contract build --package factory-contract
```

`cargo test --workspace --locked` is the workspace test command recorded in
`docs/TEST_EVIDENCE.md`. CI runs `cargo clippy`, `cargo build --verbose`,
and `cargo test --verbose` in each workspace member directory, then
`stellar contract build` at the workspace root.

Standalone ML-DSA verifier:

```bash
cd latch-verifiers/mldsa-verifier
cargo +nightly fmt -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
stellar contract build
```

Factory tests use committed dummy WASM under
`account-factory/contracts/factory-contract/testdata/`. Rebuild those
fixtures only after changing the dummy crates; see `account-factory/README.md`.

Clippy is configured in `clippy.toml` (`allow-unwrap-in-tests = true`).
Treat warnings as errors, matching CI (`-D warnings`).

## Contribution and CI notes

Follow `CONTRIBUTING.md`: start with an issue unless the change is trivial,
branch from `main`, and open a PR using `.github/pull_request_template.md`.
Match the conventions in `.claude/commands/code-quality.md`.

Pull-request CI:

- `.github/workflows/typos.yml` runs `crate-ci/typos` on every pull request.
  `_typos.toml` currently extends the dictionary with `groth`. Keep new
  prose free of spelling errors the checker will flag.
- `.github/workflows/rust.yml` runs on PRs targeting `main`, `dev`, and
  `experimental`. Markdown-only changes skip the heavy Rust steps, but the
  jobs still report. Any non-markdown change runs format, clippy, native
  build/test, and WASM build.

Do not invent extra commands, coverage thresholds, or paths that are not in
this repository.

## Agent Handoff Convention

GitHub issues and pull requests are the handoff log between local Claude
Code and cloud agents. Check labels, assignees, linked PRs, and active
branches before starting. Leave branches owned by the other side alone.

Labels already on this repository:

- `owner:claude-code` — active work owned by local Claude Code
- `owner:jarvis-cloud` — active work owned by cloud agents
- `needs:spec` — needs a technical spec or root-cause before coding
- `ready:handoff` — scoped and ready for Claude Code or a cloud agent

When handing work over, write or update a GitHub issue with:

1. **Goal** — the outcome, in one or two sentences
2. **Files & entrypoints** — crate paths, specs, and the functions or tests
   that matter
3. **Guardrails & non-goals** — audit freeze, files that stay untouched,
   and what this task will not do
4. **Verification command** — the exact format, clippy, test, or WASM
   command that proves the change
5. **Branch or PR link** — the branch name and pull request, once they exist

Apply `ready:handoff` when the issue is scoped. Apply the matching `owner:`
label when work starts. Use `needs:spec` when coding should wait.
