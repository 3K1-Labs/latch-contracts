# ML-DSA Verifier Spec

A stateless Soroban contract that verifies ML-DSA-65 (FIPS 204) signatures for Latch smart accounts. It's deployed once and shared by every account that uses an ML-DSA signer. It exists for the post-quantum account flow in the latch-web `/demo`.

**Status: demo / experimental.** Not part of `audit-v1` and not audited. Testnet only.

## Why this verifier exists

Protocol 30 ("Bell") added ML-DSA signature verification as host functions (CAP-0087). It applies to contracts only: transaction envelopes and fee payers stay Ed25519. A smart account can therefore require a post-quantum signature to authorize its actions by using an `External` signer whose verifier calls the host function.

OpenZeppelin's `stellar-accounts` has no ML-DSA verifier (OpenZeppelin/stellar-contracts#1014 is an open community request) and is still on soroban-sdk 28 (#995). This contract fills the gap without depending on `stellar-accounts`: it implements the `Verifier` interface by function name, and accounts built on `stellar-accounts` 0.7.2 call it through `VerifierClient` like any other verifier.

## Interface

| Function | Behaviour |
|---|---|
| `verify(hash: Bytes, key_data: Bytes, sig_data: Bytes) -> bool` | `true` if `sig_data` is a valid ML-DSA-65 signature over `hash` by the key committed to in `key_data`. Panics otherwise. |
| `canonicalize_key(key_data: Bytes) -> Bytes` | Length check, then returns `key_data` unchanged (already canonical). |
| `batch_canonicalize_key(key_data: Vec<Bytes>) -> Vec<Bytes>` | The same over a batch, preserving order. |

## Formats

- **`key_data`**: `sha256(public_key)`, 32 bytes.
  - An ML-DSA-65 public key is 1,952 bytes, over `stellar-accounts`' `MAX_EXTERNAL_KEY_SIZE` (256 bytes, enforced in 0.7.2), so the account stores a commitment.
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
- **Context**: `latch-mldsa-v1`.
  - Signatures made with any other context fail, including the empty context and `nido-mldsa-v1` (the format several other Stellar projects share).
  - This is the Latch ML-DSA signing convention: clients must sign with exactly this context.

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

## Tests

`cargo test` in `demo/mldsa-verifier` runs 9 tests:
- A valid signature.
- A vector from `@noble/post-quantum` 0.7.1, the library the demo's browser code uses (`test_vectors/`). The test also checks that both implementations derive the same key from the same seed.
- A wrong digest.
- A signature by another key.
- A public key that doesn't match `key_data`.
- Other contexts.
- Bad `key_data` lengths.
- Malformed `sig_data`.
- Canonicalization.

Signing in the tests uses `ml-dsa` 0.1.2, the same crate the host verifies with.

## Build

Standalone workspace (excluded from the root workspace): soroban-sdk 30 builds WASM only under stellar-cli 30+.

```bash
cd demo/mldsa-verifier
cargo test
stellar contract build   # stellar-cli >= 30.0.0
```

CI: the `standalone-crates` job in `.github/workflows/rust.yml`.

## Testnet measurements (spike, 2026-12-07)

The spike's verifier had the same logic as this contract. It was built with the CLI version check bypassed (unshaken spec), so it is not this crate's artifact.

| Step | CPU instructions | Tx bytes | Fee |
|---|---|---|---|
| Direct `verify` call | — | 5,764 | — |
| Install XLM rule + 100 XLM / 24h spending limit (ML-DSA signed) | 8.80M | 7,664 | 1.64 XLM (mostly storage rent) |
| Send 50 XLM under the limit | 5.76M | 7,004 | 0.069 XLM |
| Send 150 XLM | refused in simulation by the policy (`#3221`), nothing submitted | | |

Testnet deployment of this crate's `stellar contract build` artifact (stellar-cli 30.0.1, 2,168 bytes, wasm hash `d24c547d…7805`): `CANULMIBYMDFUYPEIWRTZ3YCH5EAPJ6QL7CXWB4LNCFAGMDK33J7W4J5`. It passed the same valid and negative `verify` checks as the spike build.

Spike deployment: verifier `CD5QPHDY4MKNSKMS35XXUXF534KYIHLCNDAK2EFXSZT5MOQBV5BNPBCZ`, account `CCCD6N2LDLUM7TXNZKCNEY4JCC3W53BJ7SNSZ62BAZMGHWMGKJI53O7U`.
