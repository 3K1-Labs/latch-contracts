# Audit Scope — Latch Contracts v1

Scope statement for the external security audit that gates mainnet. Decided 2026-09-02: **the
audit covers everything on `main` as it stands**, at the commit tagged `audit-v1` (this
document is part of that commit). Nothing else lands on `main` between that tag and the audit
report except fixes for audit findings.

**Update 2026-09-04:** the audit team requires an Almanax AI pre-scan with every finding
triaged before the engagement starts. That scan (12 findings) was worked through in
[`almanax-triage.md`](almanax-triage.md): 2 dismissed as false positives, 2 dismissed as
informational, 1 dismissed as a pre-existing accepted risk (§Known and accepted risks #1
below), and **2 real fixes + 4 CI hardening changes applied** to `main`.

**Baseline update 2026-09-08/-09:** the `audit-v1` tag was force-repointed from `ace9dbd`
(local + `origin`) to track the audit baseline, which is now PR #88 (Almanax triage) plus
PR #90 (threat-model `Tamper.2` fix in `multi-token-spending-limit-policy`: raw transfer
amounts are normalized by each token's own `decimals()` before USD pricing, and the
conversion is `checked_*` rather than saturating). The "nothing else lands" rule runs from
that commit. The build is byte-reproducible and matches the recorded 2026-09-03 testnet
artifacts for 12 of 16 crates; the 4 that differ (`timelock-vault` and
`multi-token-spending-limit-policy` from the fixes, `latch-smart-account` and
`factory-contract` from non-behavioural doc-comment/spec changes) need a fresh testnet
deploy before submission — tracked in [`BUILD.md`](BUILD.md). Threat model in
[THREAT_MODEL.md](THREAT_MODEL.md); executed test evidence in [TEST_EVIDENCE.md](TEST_EVIDENCE.md).

**Baseline update 2026-12-09 (pre-kickoff):** `audit-v1` moves from `a366bd0` to the commit
merging three changes, all made before kickoff:

1. **OpenZeppelin `0.7.2` → `0.7.3`** for
   [GHSA-jpg9-m7w4-c7wc](https://github.com/OpenZeppelin/stellar-contracts/security/advisories/GHSA-jpg9-m7w4-c7wc)
   (`Delegated` signers authorize without keys when the delegate is the direct caller of
   `__check_auth`). Our factory accepts `Delegated(any address)` with a counting threshold
   policy, so the affected configurations were reachable.
2. **Rule-0 guard** ([#94](https://github.com/3K1-Labs/latch-contracts/issues/94)):
   `LatchSmartAccount` refuses `remove_context_rule(0)` (`AdminRuleNotRemovable = 4002`) and
   `update_context_rule_valid_until(0, Some(_))` (`AdminRuleNotExpirable = 4003`). Rule 0 is
   the constructor's `Default` rule and the account's only admin lane; losing it locks the
   account permanently, `upgrade` included. OZ's v0.8.0 audit (L-02) records the same gap
   upstream; OZ resolved it with documentation only.
3. **Multi-token spending-limit policy requires a signer.** `enforce` ignored its
   `authenticated_signers` argument, so a `CallContract(token)` rule whose only policy was
   `multi-token-spending-limit-policy` authorized transfers up to the USD cap with an empty
   signer map. Found by an internal repro (2026-10-17); no client installs this policy. It
   now fails with `NoAuthenticatedSigners = 13`, matching our other policies and OZ's
   `spending_limit` (`NotAllowed`). Regression tests drive `do_check_auth` end to end.

All 16 contracts are rebuilt with stellar-cli 30.0.1 and redeployed; hashes in
[`BUILD.md`](BUILD.md).

**Scope update 2026-12-22 (agreed with OtterSec, no change to the timeline):** the ML-DSA-65
verifier (`latch-verifiers/mldsa-verifier`) replaces `latch-verifiers/secp256k1-verifier`.
No Latch client used the secp256k1 verifier, and it will not be deployed to mainnet; its crate
and spec were moved off `main` to branch `archive/secp256k1-verifier`. The ML-DSA verifier gives
accounts a post-quantum signer (see Known risk 7). `audit-v1` moves to the commit merging
this change, so the report covers one commit. No other contract changed.

## In scope

Every deployable crate in the Cargo workspace, plus the standalone `latch-verifiers/mldsa-verifier`
workspace. Line counts are non-blank, non-comment Rust in
`src/` excluding test modules; test counts are `cargo test` results on 2026-09-02, all passing.

| Crate | Role | Src lines | Tests |
|---|---|---|---|
| `latch-smart-account` | The account. Thin over OZ `SmartAccount`; Latch-specific: self-authorized `upgrade()`, `deploy_contract`, `batch_add_signer` | 127 | 23 |
| `account-factory/contracts/factory-contract` | Deterministic account deployment, signer canonicalization, salt derivation (`latch.factory.account.v2`) | 296 | 24 |
| `latch-verifiers/ed25519-verifier` | Wrapper over OZ `ed25519` verifier | 21 | 8 |
| `latch-verifiers/p256-verifier` | Stateless raw P-256, own input validation | 45 | 19 |
| `latch-verifiers/webauthn-verifier` | WebAuthn assertion parsing over P-256 | 29 | 19 |
| `latch-verifiers/mldsa-verifier` | Stateless ML-DSA-65 over the Protocol 30 host function; `key_data = sha256(public_key)`. Own workspace on soroban-sdk 30; counts as of 2026-12-22 | 59 | 16 |
| `policies/threshold-policy` | Wrapper over OZ `simple_threshold` | 52 | 0 (see below) |
| `policies/weighted-threshold-policy` | Wrapper over OZ `weighted_threshold` | 68 | 0 (see below) |
| `policies/session-policy` | Latch-original: per-rule allowed-function list | 172 | 14 |
| `policies/spending-limit-policy` | Wrapper over OZ `spending_limit` | 50 | 0 (see below) |
| `policies/multi-token-spending-limit-policy` | Latch-original: oracle-denominated limit across tokens | 225 | 23 |
| `policies/parameter-scoped-policy` | Latch-original: Zodiac-Roles-style argument conditions | 304 | 28 |
| `policies/recipient-allowlist-policy` | Latch-original: recipient allowlist | 202 | 8 |
| `fee-forwarder` | Wrapper over OZ `fee-abstraction` + `access` roles; relayer-sponsored gasless calls | 65 | 15 |
| `templates/timelock-vault` | User-deployed personal contract | 80 | 14 |
| `templates/vesting-schedule` | User-deployed personal contract | 242 | 18 |

Counts are as of 2026-09-02. Since then, two in-scope crates changed executable logic:
`templates/timelock-vault` gained a permissionless `bump_ttl()` keep-alive (Almanax #3; now
17 tests), and `policies/multi-token-spending-limit-policy` gained oracle price/timestamp
validation in `fetch_price` (Almanax #7/#8) plus per-token `decimals()` normalization and
checked USD conversion (threat-model `Tamper.2`, PR #90; now 33 tests). See
[`almanax-triage.md`](almanax-triage.md) and [`THREAT_MODEL.md`](THREAT_MODEL.md).

**Where to spend the time.** The Latch-original logic is concentrated in `factory-contract`,
`session-policy`, `parameter-scoped-policy`, `multi-token-spending-limit-policy`,
`recipient-allowlist-policy`, the raw P-256 and ML-DSA verifiers, and `vesting-schedule`. Everything else is a
deployable shell over audited OZ code, where the interesting questions are wiring and
authorization (who can call what), not algorithmic.

**Crates with no in-crate tests.** `threshold-policy`, `weighted-threshold-policy` and
`spending-limit-policy` are single-file wrappers with no test module. `spending-limit-policy`
is exercised end-to-end by `latch-smart-account`'s tests; the two threshold crates are not
exercised anywhere in the workspace. Flagging rather than hiding it.

## Explicitly out of scope

- `demo/modified-ed25519-verifier` — reference only, documented as never-to-be-deployed.
- `secp256k1-verifier` — removed from `main` on 2026-12-22 and kept on
  branch `archive/secp256k1-verifier` for possible demo use. Not deployed to mainnet.
- `account-factory/contracts/dummy-account`, `dummy-singleton` — test fixtures.
- `references/` — gitignored third-party clones for reading, not built or shipped.
- The `experimental` branch, in particular [PR #53](https://github.com/3K1-Labs/latch-contracts/pull/53)
  (on-chain signer-change enforcement). Deliberately parked until after launch; see
  "Known and accepted risks" below.
- Open PRs [#81](https://github.com/3K1-Labs/latch-contracts/pull/81),
  [#72](https://github.com/3K1-Labs/latch-contracts/pull/72),
  [#55](https://github.com/3K1-Labs/latch-contracts/pull/55),
  [#52](https://github.com/3K1-Labs/latch-contracts/pull/52) — held until after the audit
  snapshot; they add new contracts, not changes to audited ones.
- Client code (`latch-web-extension`, `latch-mobile`, `latch-relayer`, `latch-api`).

## Dependencies

All OpenZeppelin crates are pinned to `=0.7.3` (`stellar-accounts`, `stellar-contract-utils`,
`stellar-fee-abstraction`, `stellar-access`, `stellar-macros`, `stellar-tokens`). `soroban-sdk`
is `26.1`. No git or path dependencies. `Cargo.lock` is committed.

`latch-verifiers/mldsa-verifier` is a separate workspace with its own committed `Cargo.lock`:
`soroban-sdk 30.0.0` (the first with the CAP-0087 `ml_dsa_65_verify` host function) and no
OpenZeppelin dependency. It implements OZ's `Verifier` interface by function name, so the
0.7.3 account calls it unchanged. Its dev-dependencies (`ml-dsa` 0.1.2, `sha2`, `p256`) are
test-only.

OZ audits `.0` releases only. `0.7.3` is the audited `v0.7.0` plus two unaudited code changes,
both in `stellar-accounts`: the `0.7.1` spending-limit zero-amount fix, and the `0.7.3`
GHSA-jpg9 fix (`smart_account/storage.rs`, `mod.rs`). `0.7.2` was documentation only. **We ask
the audit team to review the `v0.7.0` → `v0.7.3` diff of `packages/accounts`.** OZ's v0.8.0
audit report lists the GHSA issue as CR-01 but records no review of the final fix.

The latest stable release is `0.8.0` (audited). It needs `soroban-sdk 28`, changes the signed
digest (breaking for every client's signing code) and renumbers error codes. Migration is
planned as separate work; see Known risk 5.

## Trust assumptions and privileged roles

- **Factory** has no admin, no upgrade, no pause. Config is set once in the constructor and is
  immutable. The only privileged moment is the deployment transaction itself.
- **Smart account** authorizes its own `upgrade()`, `deploy_contract`, and signer/policy
  management through its own `__check_auth`; there is no external admin. `deploy_contract`
  calls `e.current_contract_address().require_auth()` so `__check_auth` sees a
  `CallContract(self)` / `Default` context. Rule 0 (the constructor's `Default` rule) can
  never be removed or given an expiry; its signers and policies can still be changed.
- **Verifiers and policies** are stateless (verifiers) or keyed per `(smart_account, rule_id)`
  (policies); none has an admin.
- **`fee-forwarder`** is the one contract with live roles: `admin`, `manager`, and the
  `executor` set (the relayer's operating addresses). Role grant/revoke is available
  post-deploy. Key custody for `admin`/`manager` is an operational decision tracked in
  [issue #84](https://github.com/3K1-Labs/latch-contracts/issues/84), not a code question.
- **Templates** are deployed by end users for themselves; Latch holds no role in them.

## Known and accepted risks (please confirm, don't rediscover)

1. **Signer-set divergence on policy-attached rules.** OZ's `remove_signer` only requires "at
   least one signer *or* one policy" per rule; it does not consult attached policies. So a
   removal can leave a threshold unreachable, or leave a rule with zero signers and a policy
   that rejects zero signers, permanently disabling that rule. OZ documents this as an
   administrator responsibility (`simple_threshold` module docs; `v0.7.0` audit trust
   assumptions for `weighted_threshold`). We reproduced both cases against 0.7.2 and against
   `LatchSmartAccount` (issues [#38](https://github.com/3K1-Labs/latch-contracts/issues/38),
   [#77](https://github.com/3K1-Labs/latch-contracts/issues/77)). **Decision:** on-chain
   enforcement exists on `experimental` (PR #53) but overriding `SmartAccount`'s core methods
   is deferred to after launch; v1 mitigates client-side
   ([latch-mobile#69](https://github.com/3K1-Labs/latch-mobile/issues/69)). We would value
   the auditor's view on whether OZ has since shipped or recommended a contract-level answer.
2. **Factory creates accounts with `Ed25519` and `WebAuthn` signers only.** `p256-verifier` and
   `mldsa-verifier` are deployed singletons but can only be attached after creation via the
   account's own signer management. This is the intended v1 shape.
3. **ML-DSA key registration and loss are client responsibilities.** `mldsa-verifier` stores
   only `sha256(public_key)`, so it cannot tell whether a registered `key_data` matches a real
   key, and it cannot help a user who loses the key. On a rule that needs every signer, either
   mistake locks that rule; on rule 0 that is the account's admin lane. Clients must check a
   signature from the new key before adding it and offer recovery. Signatures use the empty
   FIPS 204 context (details in the verifier's spec).
4. **No storage-migration strategy** for a future breaking account change. None exists yet to
   migrate; the `upgrade()` mechanism is OZ's `update_current_contract_wasm` wrapper.
5. **Signatures are not bound to the account (OZ 0.7.x, fixed in 0.8.0).** The digest a signer
   signs is `sha256(signature_payload || context_rule_ids)`, and `signature_payload` carries
   no authorizer address ([OZ #876](https://github.com/OpenZeppelin/stellar-contracts/issues/876)).
   A signature made for account A also verifies on account B when both list the same external
   key and the nonce, expiry and invocation tree are identical. The shared key is common in
   Latch: one passkey can create several accounts (`account_salt`), and extension shared
   wallets reuse the member's personal passkey. An identical invocation is not: every Latch
   contract either names the account in the call or requires one fixed owner. The two cases we
   found are minor: (a) `fee-forwarder` authorizes `user` over an argument list that omits
   `user`, so a holder of the `executor` role could charge a second account sharing the key
   one fee (at most `max_fee_amount`, paid to the forwarder) for a call that needs no approval
   from it; (b) a shared wallet listing two `Delegated` accounts that share one passkey counts
   one signature as two votes. Fixed by OZ 0.8.0 (PR #868: the digest binds the account
   address), which we plan to adopt after this audit ([#103](https://github.com/3K1-Labs/latch-contracts/issues/103)).
6. **CAP-71 `delegate_auth` variant of GHSA-jpg9 (OZ v0.8.0 audit, CR-01).** If another custom
   account D delegates its authentication to a Latch account A via `delegate_auth`, and A lists
   `Delegated(D)`, D is authorized without a key. A cannot detect this; the victim is D. No
   Latch flow uses `delegate_auth`.
7. **Admin signers are quantum-vulnerable.** Rule 0's signers are P-256 (passkey) or Ed25519
   keys. The rule-0 guard fixes the rule, not its signers: they can still be replaced with
   `add_signer` / `remove_signer`, which is the migration path to a post-quantum verifier. The
   migration must happen before a break, since a forged signature controls rule 0. The
   in-scope `mldsa-verifier` is that migration target: adding an ML-DSA signer to rule 0
   (tested as passkey + ML-DSA, both required) needs no account change.
8. **One signature can approve a dApp call and an admin change together
   ([#99](https://github.com/3K1-Labs/latch-contracts/issues/99), defense in depth for
   GHSA-8hrp-6gcr-xm48).** Accounts have one `Default` rule, and `Default` matches every
   context, including `Contract(self, …)`. A dApp-built invocation tree such as
   `dapp::swap` → `<account>::add_signer` produces both contexts under one signature, so the
   user's approval of the swap also authorizes `add_signer`, `add_context_rule` or `upgrade`.
   Today the wallet clients refuse dApp requests that touch the account itself
   ([latch-web-extension#113](https://github.com/3K1-Labs/latch-web-extension/pull/113),
   [latch-api#139](https://github.com/3K1-Labs/latch-api/issues/139)); the contract does not.
   Two consequences we know of:
   - **A stricter admin rule does not help while `Default` exists.** A
     `CallContract(self)` rule with a higher threshold (as latch-mobile installs when pairing
     a second device) does not narrow `Default`; the signer picks the rule per context in
     `AuthPayload.context_rule_ids`, so one `Default` signer can still authorize self-calls.
   - **The on-chain check #99 proposes is partial.** Refusing a signature whose contexts mix
     self and non-self calls stops the nested case, but each authorization entry is checked
     separately, so a dApp can put the self-call in a second entry of the same transaction.
     That costs the attacker a second, separate passkey prompt; it does not remove the need
     for the client check. It would also refuse admin calls routed through `fee-forwarder`
     (forwarder and self contexts under one signature).

   **Decision:** no contract change for this audit; rely on the client checks and document
   the risk. We would value the auditor's view on whether the account should enforce this
   on-chain, and in which form (the mixing check, or a separate admin lane that `Default`
   cannot use).

## Build reproducibility

`stellar contract build` (stellar-cli ≥ 25.2.0; the audit-candidate hashes are built with
30.0.1, which CI also uses; 27.1.0 produces different bytes) at the workspace root builds all
crates. A plain `cargo build --target wasm32v1-none` fails by design (soroban-sdk
`experimental_spec_shaking_v2`). The build is deterministic: a rebuild at `ace9dbd`
reproduces all 16 recorded 2026-09-03 testnet hashes byte-for-byte, and a rebuild at the
`audit-v1` commit `6b34ccc` reproduced 12 of them with 27.1.0. The current audit-candidate
hashes, built with 30.0.1, are in [`BUILD.md`](BUILD.md). The ML-DSA verifier is built
separately, with `stellar contract build` inside `latch-verifiers/mldsa-verifier`. Archived artifacts for the
submitted commit go under `deployments/artifacts/` at deployment time.
