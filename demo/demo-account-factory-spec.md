# Demo Account Factory Spec

A copy of the `audit-v1` account factory (`account-factory/contracts/factory-contract`) with one addition: a third external signer kind, **`MlDsa65`**, whose verifier is the ML-DSA-65 verifier (`demo/mldsa-verifier`). It deploys the latch-web `/demo`'s post-quantum accounts. It can also deploy passkey (WebAuthn) and Ed25519 accounts, so both demo flows can share it.

**Status: demo / experimental.** Not part of `audit-v1` and not audited. The audited factory is unchanged; this crate is a separate copy, so it can be reviewed as a diff against it.

## Why a factory

The demo server's bundler pays for every deployment either way. Going through a factory instead of deploying the account contract directly:

- **Stable addresses.** The address comes from the factory and the signer settings, not from the bundler's key, so rotating the bundler doesn't change predicted addresses or break account lookups.
- **Fixed on-chain config.** The account wasm hash and the verifier addresses are set once in the constructor (no admin, no upgrade). A server bug can't deploy an account with the wrong verifier, and every account emits `AccountCreated`.
- **On-chain validation.** An ML-DSA `key_data` that isn't a 32-byte commitment is refused.
- **Open to anyone.** Anyone can call `create_account`, e.g. from the SDK or Stellar Lab, without our server.
- **One client path.** latch-web's `chain.ts` already uses a factory for passkeys; the post-quantum flow only changes `signer_kind`.

## Differences from the audit-v1 factory

| | audit-v1 factory | demo factory |
|---|---|---|
| `SignerKind` | `Ed25519`, `WebAuthn` | adds `MlDsa65` |
| `FactoryConfig` / constructor | `(wasm_hash, ed25519_verifier, webauthn_verifier, threshold_policy)` | `(wasm_hash, ed25519_verifier, webauthn_verifier, mldsa_verifier, threshold_policy)` |
| `MlDsa65` key check | — | `key_data.len() == 32`, else `InvalidMlDsaKey` (14) |
| Constructor check | — | `mldsa_verifier` must be a deployed contract, else `InvalidMlDsaVerifier` (15) |
| Signer ordering / salt code | Ed25519 `0x01`, WebAuthn `0x02` | adds MlDsa65 `0x03` |
| Deploy-salt domain | `latch.factory.account.v2` | `latch.demo-factory.account.v1` |

Everything else is identical: signer canonicalization and duplicate rejection, threshold rules, the threshold policy for multisig, idempotent `create_account`, and the `AccountCreated` event.

## ML-DSA signers

- `key_data` = `sha256(public_key)` (32 bytes), passed through unchanged as `Signer::External(mldsa_verifier, key_data)`. That's the format `demo/mldsa-verifier` expects; see `demo/mldsa-verifier-spec.md`.
- The factory never runs ML-DSA itself; it only stores the verifier address. So it stays on soroban-sdk 26.1 in the root workspace, unlike the verifier.
- An ML-DSA signer can be combined with passkey or Ed25519 signers in a multisig, under the same threshold rules. The demo's flow uses an ML-DSA-only account.

## Tests

`cargo test -p demo-account-factory` runs 31 tests: the factory's 24, adjusted for the extra constructor argument, plus 7 for ML-DSA:
- The constructor rejects an undeployed ML-DSA verifier.
- Key data that isn't 32 bytes is rejected (0, 31, 33, and a raw 1,952-byte key).
- An ML-DSA signer and an Ed25519 signer with the same key bytes get different addresses.
- Duplicate ML-DSA signers are rejected.
- `create_account` with an ML-DSA signer deploys at the predicted address.
- A passkey + ML-DSA 2-of-2 multisig deploys at the predicted address.
- With the real `smart_account` wasm (archived `85f4e1d7…`), the Default rule's signer is `External(mldsa_verifier, key_data)`.

## Testnet deployment (2026-12-07)

`stellar contract build --package demo-account-factory` with stellar-cli 30.0.1: 9,312 bytes, wasm hash `4b4b469dc6470791edcc8d31cf9d6918bb43b7c6fc0b8dc5579261d7bbcbcdd9`.

| | Address |
|---|---|
| Demo factory | `CBJVHO4G6UNPS7B5PFNIOZQRCRQ425ULBJ2LV256AD6KQSB4NEDF7QHF` |
| Account wasm hash | `85f4e1d77f4f9efab5e8b3effb6d10719951d2355337ba459bc9593fb36fae18` |
| Ed25519 verifier | `CAD6GFOCK2ISL7TA6QAZFY4QICS2AWSETXIKIACNSCPGXGOK7WOIME4U` (same as the current testnet factory) |
| WebAuthn verifier | `CDBBGLSWWHWK52REY7GK5HWAQGAJJ4GP5O75LOM3F4INN6W4KT6DPBVY` (same as the current testnet factory) |
| ML-DSA verifier | `CANULMIBYMDFUYPEIWRTZ3YCH5EAPJ6QL7CXWB4LNCFAGMDK33J7W4J5` (`demo/mldsa-verifier`, 3K1-Labs/latch-contracts#101) |
| Threshold policy | the current testnet factory's |

End-to-end run on testnet through this factory, with an account whose only signer is ML-DSA-65:

| Step | Result | CPU | Tx bytes | Fee |
|---|---|---|---|---|
| `create_account` | address equals `get_account_address` | 2.83M | 1,076 | 0.021 XLM |
| Install XLM rule + 100 XLM / 24h limit | SUCCESS | 7.06M | 7,652 | 0.075 XLM |
| Send 50 XLM | SUCCESS | 5.74M | 7,004 | 0.071 XLM |
| Send 150 XLM | refused in simulation by the policy (`#3221`), nothing submitted | | | |

Account: `CAKMHHH4VKN6FTL7IG5LDA2NKOMT4ZACIRXQLJFLX3RRHYCRVLQ37RTR`.

This is a demo deployment, so it isn't archived under `deployments/` (that folder is for deployments meant to persist).
