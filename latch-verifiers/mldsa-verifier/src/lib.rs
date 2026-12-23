#![no_std]
//! ML-DSA-65 verifier for Latch / OpenZeppelin smart accounts.
//!
//! A stateless contract that implements the OpenZeppelin `Verifier`
//! interface (`verify`, `canonicalize_key`, `batch_canonicalize_key`) by
//! name, without depending on `stellar-accounts`, so it can use soroban-sdk
//! 30 and the Protocol 30 ML-DSA host function (CAP-0087) while accounts
//! built on stellar-accounts 0.7.x call it as an `External` signer's verifier.
//!
//! Formats (see `latch-verifiers/mldsa-verifier-spec.md`):
//! - `key_data` = `sha256(public_key)`, 32 bytes. ML-DSA-65 public keys are
//!   1,952 bytes, over stellar-accounts' 256-byte `MAX_EXTERNAL_KEY_SIZE`.
//! - `sig_data` = XDR of [`MlDsaSigData`] `{ public_key, signature }`.
//! - The signed message is the 32-byte auth digest the account passes in
//!   `hash`, signed with pure ML-DSA (FIPS 204) and the empty context
//!   ([`CONTEXT`]).

use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, panic_with_error, xdr::FromXdr, Bytes,
    BytesN, Env, Vec,
};

/// FIPS 204 context string. Empty: the default every ML-DSA signer produces,
/// so any standard ML-DSA-65 signer, including hardware keys that can't set a
/// context, can sign for an account. The signed message is the account's auth
/// digest, which already binds the network, nonce, expiry and invocation.
pub const CONTEXT: &[u8] = b"";

/// Length of `key_data`: a SHA-256 commitment to the public key.
pub const KEY_DATA_LEN: u32 = 32;

/// Signature data carried in the smart account's `AuthPayload`.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct MlDsaSigData {
    /// Encoded ML-DSA-65 verifying key (FIPS 204), 1,952 bytes.
    pub public_key: BytesN<1952>,
    /// Encoded ML-DSA-65 signature (FIPS 204), 3,309 bytes.
    pub signature: BytesN<3309>,
}

#[contracterror]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum MlDsaVerifierError {
    /// `key_data` is not 32 bytes.
    InvalidKeyData = 3100,
    /// `sig_data` is well-formed XDR but not an `MlDsaSigData` (bytes that are
    /// not XDR at all are rejected by the host's decoder first).
    InvalidSigData = 3101,
    /// `sha256(sig_data.public_key)` does not equal `key_data`.
    KeyMismatch = 3102,
}

#[contract]
pub struct MlDsaVerifier;

#[contractimpl]
impl MlDsaVerifier {
    /// Verify an ML-DSA-65 signature over the smart account's auth digest.
    ///
    /// Returns `true` on success. Panics on any failure: a contract error
    /// (3100–3102) for malformed input or a key mismatch, or
    /// `Error(Crypto, InvalidInput)` from the host when the signature does not
    /// verify (wrong message, key or context).
    pub fn verify(e: Env, hash: Bytes, key_data: Bytes, sig_data: Bytes) -> bool {
        check_key_data(&e, &key_data);
        let sig = MlDsaSigData::from_xdr(&e, &sig_data)
            .unwrap_or_else(|_| panic_with_error!(&e, MlDsaVerifierError::InvalidSigData));
        let committed: Bytes = e.crypto().sha256(&sig.public_key.clone().into()).to_bytes().into();
        if committed != key_data {
            panic_with_error!(&e, MlDsaVerifierError::KeyMismatch);
        }
        e.crypto().ml_dsa_65_verify(
            &sig.public_key,
            &hash,
            &sig.signature,
            &Bytes::from_slice(&e, CONTEXT),
        );
        true
    }

    /// `key_data` is already canonical (a fixed-length hash): returned as is
    /// after the length check, so the account's duplicate-signer check compares
    /// key commitments.
    pub fn canonicalize_key(e: Env, key_data: Bytes) -> Bytes {
        check_key_data(&e, &key_data);
        key_data
    }

    /// [`Self::canonicalize_key`] over a batch, preserving order.
    pub fn batch_canonicalize_key(e: Env, key_data: Vec<Bytes>) -> Vec<Bytes> {
        let mut out = Vec::new(&e);
        for key in key_data.iter() {
            check_key_data(&e, &key);
            out.push_back(key);
        }
        out
    }
}

fn check_key_data(e: &Env, key_data: &Bytes) {
    if key_data.len() != KEY_DATA_LEN {
        panic_with_error!(e, MlDsaVerifierError::InvalidKeyData);
    }
}

#[cfg(test)]
mod account_test;
#[cfg(test)]
mod test;
