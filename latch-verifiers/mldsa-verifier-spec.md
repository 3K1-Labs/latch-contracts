# ML-DSA Verifier Spec

A stateless Soroban contract that verifies ML-DSA-65 (FIPS 204) signatures for Latch smart accounts. It's deployed once and shared by every account that uses an ML-DSA signer. The latch-web `/demo` is its first user.

**Status: audit candidate, not yet audited.** It's outside `audit-v1` and the OtterSec engagement that started on 21 December 2026, and is deferred to a later one. Testnet only until it's audited.

## Why this verifier exists

Protocol 30 ("Bell") added ML-DSA signature verification as host functions (CAP-0087). It applies to contracts only: transaction envelopes and fee payers stay Ed25519. A smart account can therefore require a post-quantum signature to authorize its actions by using an `External` signer whose verifier calls the host function.

OpenZeppelin's `stellar-accounts` has no ML-DSA verifier (OpenZeppelin/stellar-contracts#1014 is an open community request) and is still on soroban-sdk 28 (#995). This contract fills the gap without depending on `stellar-accounts`: it implements the `Verifier` interface by function name, and accounts built on `stellar-accounts` 0.7.x call it through `VerifierClient` like any other verifier. It works with the `audit-v1` account unchanged.

## Interface

| Function | Behaviour |
|---|---|
| `verify(hash: Bytes, key_data: Bytes, sig_data: Bytes) -> bool` | `true` if `sig_data` is a valid ML-DSA-65 signature over `hash` by the key committed to in `key_data`. Panics otherwise. |
| `canonicalize_key(key_data: Bytes) -> Bytes` | Length check, then returns `key_data` unchanged (already canonical). |
| `batch_canonicalize_key(key_data: Vec<Bytes>) -> Vec<Bytes>` | The same over a batch, preserving order. |

## Formats

- **`key_data`**: `sha256(public_key)`, 32 bytes.
  - An ML-DSA-65 public key is 1,952 bytes, over `stellar-accounts`' `MAX_EXTERNAL_KEY_SIZE` (256 bytes, enforced in 0.7.x), so the account stores a commitment.
  - Two signers with the same key therefore canonicalize to the same bytes, and the account's duplicate-signer check works.
- **`sig_data`**: XDR of the contract type:
  ```rust
  struct MlDsaSigData {
      public_key: BytesN<1952>, // FIPS 204 encoded verifying key
      signature: BytesN<3309>,  // FIPS 204 encoded signature
  }
  ```
  Encoded as an `ScMap` with symbol keys in sorted order, 5,332 bytes.
- **Message**: the 32-byte `hash` the account passes in, which is the account's auth digest: `sha256(signature_payload || xdr(context_rule_ids))`.
- **Algorithm**: pure ML-DSA-65 (`ML-DSA.Verify`, FIPS 204 Algorithm 3), not HashML-DSA.
- **Context**: empty, the FIPS 204 default.
  - Signatures made with any non-empty context fail, including `latch-mldsa-v1` (this verifier's earlier label) and `nido-mldsa-v1` (shared by Starseal, Perch and the Nido PR).
  - Why empty: every ML-DSA signer produces it, so any standard ML-DSA-65 signer can sign for an account, including hardware keys (Secure Enclave, Android Keystore) whose context support we haven't confirmed. It's also what stellar/soroban-examples' `ml_dsa_account` uses.
  - What it gives up: a label would also stop the same key's signatures from another app verifying here. The signed message is the account's auth digest, which already binds the network, nonce, expiry and invocation, and Latch ML-DSA keys are made for Latch only.
  - OpenZeppelin hasn't chosen a context yet (OpenZeppelin/stellar-contracts#1014). If it picks a non-empty one before launch, this is a one-constant change.

## Errors

| Code | Name | When |
|---|---|---|
| 3100 | `InvalidKeyData` | `key_data` is not 32 bytes (`verify`, `canonicalize_key`, `batch_canonicalize_key`). |
| 3101 | `InvalidSigData` | `sig_data` is well-formed XDR but not an `MlDsaSigData`. Bytes that aren't XDR at all are rejected by the host decoder first. |
| 3102 | `KeyMismatch` | `sha256(sig_data.public_key) != key_data`. |
| `Error(Crypto, InvalidInput)` | (host) | The signature doesn't verify: wrong message, wrong key, wrong context, or a malformed signature. |

These codes overlap the range #1014 proposes for an OpenZeppelin verifier (3100–3109). That's harmless while the two are separate contracts. Renumber if this ever moves into `stellar-accounts`.

## Security notes

- **The digest doesn't bind the account address.** It commits to the network, nonce, signature expiry, the invocation and the selected rule ids, but not to which account is signing. This is the same for every `stellar-accounts` verifier (WebAuthn, Ed25519). Replay across accounts needs the same signer on both accounts and the same nonce.
- **Only the account's authorization is post-quantum.** The transaction source and fee payer (the demo's bundler) still sign with Ed25519. A quantum attacker who recovers that key can spend its fee balance and block submissions, but can't authorize anything on the smart account.
- **Key custody is the client's responsibility.** The `/demo` keeps the ML-DSA seed in browser storage (IndexedDB). That's acceptable for a testnet demo, not for production funds.
- **Verification runs in the host.** The ML-DSA code is Stellar Core's (the `ml-dsa` crate in soroban-env-host 30), not code in this contract. This contract only does the commitment check and the XDR decoding.

## Threat model

The assets, actors and trust boundaries are those of `docs/THREAT_MODEL.md`. This contract has no storage, admin, upgrade function or token access, so the only thing it can get wrong is its answer to "did this key sign this digest?".

| Threat | Response |
|---|---|
| **Forged signature** is accepted for a signer. | The host checks the ML-DSA signature. The contract checks that the supplied public key hashes to `key_data` first, so an attacker can't bring their own key. |
| **Key substitution:** a second public key with the same `key_data`. | Needs a SHA-256 second preimage. |
| **Signature reuse** from another app or protocol. | The account's digest: another app would have to get the user to sign this exact 32-byte Soroban digest. No context label, so a key reused in another app that signs arbitrary 32-byte messages is the residual risk; keys are made for Latch only. Reuse across two Latch accounts sharing a key is the known risk described under Security notes. |
| **Duplicate signer** counted twice towards a threshold. | `key_data` is a fixed-length hash, so equal keys have equal `key_data` and the account rejects the second one. |
| **Malformed input** causes a wrong answer. | `verify` never returns `false`: it returns `true` or panics, so a bad input fails the transaction. |
| **Bad key registered by the client.** Any 32 bytes are accepted as `key_data`. | Not detectable here, because the public key isn't known until signing. On a rule that needs every signer, a wrong hash locks that rule. Clients must check a signature against the new key before adding it. |
| **Lost ML-DSA key** on a rule that needs every signer. | Not solved by this contract. The rule can't be used again, and on rule 0 that locks admin access. Clients need a recovery plan before offering this. |
| **Bug in the host's ML-DSA code.** | Out of this contract's control; it's part of Stellar Core. |

## Tests

`cargo test` in `latch-verifiers/mldsa-verifier` runs 16 tests.

End to end against the audited account (`src/account_test.rs`), with real authorization entries and signatures. The account and WebAuthn verifier are the `audit-v1` binaries, committed in `testdata/`, and a test checks their hashes against `docs/BUILD.md` at that tag:
- An ML-DSA-only account sends a payment.
- It refuses another key, no signature, a forged signature, and a signature for a different amount.
- A passkey account adds an ML-DSA signer to its Default rule. After that neither signature is enough alone, and both together are.
- Adding the same ML-DSA key twice is refused.

The verifier on its own (`src/test.rs`):
- A valid signature.
- A vector from `@noble/post-quantum` 0.7.1, the library the demo's browser code uses (`test_vectors/`). The test also checks that both implementations derive the same key from the same seed.
- A wrong digest.
- A signature by another key.
- A public key that doesn't match `key_data`.
- Non-empty contexts, including `latch-mldsa-v1` and `nido-mldsa-v1`.
- Bad `key_data` lengths.
- Malformed `sig_data`.
- Canonicalization.

Signing in the tests uses `ml-dsa` 0.1.2, the same crate the host verifies with.

## Build

Standalone workspace (excluded from the root workspace): soroban-sdk 30 builds WASM only under stellar-cli 30+.

```bash
cd latch-verifiers/mldsa-verifier
cargo test
stellar contract build   # stellar-cli >= 30.0.0
```

| | |
|---|---|
| WASM hash | `4aaa1784670f464110d2213ec23a8d7433fb76e6985fd7f0e93bd31303d2506f` |
| Size | 2,143 bytes |
| Built with | stellar-cli 30.0.1, soroban-sdk 30.0.0, Rust 1.94.1, committed `Cargo.lock` |

This build isn't deployed yet. Once it is, check the deployment with `stellar contract fetch --network testnet --id <id> --out-file onchain.wasm` and `shasum -a 256 onchain.wasm`.

CI: the `standalone-crates` job in `.github/workflows/rust.yml`.

**Audit tag:** `mldsa-verifier-audit-v1`, to be created on the commit handed to the auditors. The scope is `latch-verifiers/mldsa-verifier/` and this file. It's separate from `audit-v1` because this crate has its own lockfile and soroban-sdk version.

## Testnet measurements (spike, 2026-12-07)

The spike's verifier had the same logic as this contract. It was built with the CLI version check bypassed (unshaken spec), so it is not this crate's artifact.

| Step | CPU instructions | Tx bytes | Fee |
|---|---|---|---|
| Direct `verify` call | — | 5,764 | — |
| Install XLM rule + 100 XLM / 24h spending limit (ML-DSA signed) | 8.80M | 7,664 | 1.64 XLM (mostly storage rent) |
| Send 50 XLM under the limit | 5.76M | 7,004 | 0.069 XLM |
| Send 150 XLM | refused in simulation by the policy (`#3221`), nothing submitted | | |

Testnet deployment of the **previous** build, which signed with the context `latch-mldsa-v1` (stellar-cli 30.0.1, 2,168 bytes, `4db93c25ed4d0a7e0afffe6bca55e1ba572b3e7166f8eeb9c0b63af17c2fec14`): `CANULMIBYMDFUYPEIWRTZ3YCH5EAPJ6QL7CXWB4LNCFAGMDK33J7W4J5`. It passed the same valid and negative `verify` checks as the spike build. The latch-web `/demo` still signs for it with that context; both move to the empty context together when this build is deployed.

Spike deployment: verifier `CD5QPHDY4MKNSKMS35XXUXF534KYIHLCNDAK2EFXSZT5MOQBV5BNPBCZ`, account `CCCD6N2LDLUM7TXNZKCNEY4JCC3W53BJ7SNSZ62BAZMGHWMGKJI53O7U`.
