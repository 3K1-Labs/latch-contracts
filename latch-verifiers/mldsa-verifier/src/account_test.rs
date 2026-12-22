//! End-to-end tests against the audited account: real signatures, real
//! authorization entries and the `audit-v1` binaries in `testdata/`, with no
//! mocked auth on the paths under test.

extern crate std;

use p256::ecdsa::{signature::hazmat::PrehashSigner, Signature as P256Signature, SigningKey};
use sha2::{Digest, Sha256};
use soroban_sdk::{
    contracttype,
    testutils::{Address as _, Ledger as _},
    token::{StellarAssetClient, TokenClient},
    vec,
    xdr::{
        Hash, HashIdPreimage, HashIdPreimageSorobanAuthorization, InvokeContractArgs, Limits,
        ScSymbol, ScVal, SorobanAddressCredentials, SorobanAuthorizationEntry,
        SorobanAuthorizedFunction, SorobanAuthorizedInvocation, SorobanCredentials, ToXdr,
        WriteXdr,
    },
    Address, Bytes, BytesN, Env, IntoVal, Map, TryFromVal, Val, Vec,
};

use crate::{
    test::{sig_data, Signer as MlDsaKey},
    MlDsaVerifier, CONTEXT,
};

mod account {
    soroban_sdk::contractimport!(file = "testdata/smart_account.wasm");
}
use account::{AuthPayload, Signer};

const WEBAUTHN_WASM: &[u8] = include_bytes!("../testdata/webauthn_verifier.wasm");

/// Hashes recorded in `docs/BUILD.md` at the `audit-v1` tag.
const ACCOUNT_HASH: &str = "a4f6c051d6ec4224488505c3f395cc52b9480f8469baf9f43e479235f0341723";
const WEBAUTHN_HASH: &str = "2ebe0d4132aa3d054748e537f837f28cd462f2a8850741b011a0effba4337f47";

const DEFAULT_RULE: u32 = 0;

/// Mirrors `stellar_accounts::verifiers::webauthn::WebAuthnSigData`.
#[contracttype]
pub struct WebAuthnSigData {
    pub signature: BytesN<64>,
    pub authenticator_data: Bytes,
    pub client_data: Bytes,
}

/// A key that can answer the account's auth digest.
enum Key<'a> {
    MlDsa(&'a MlDsaKey),
    Passkey(&'a SigningKey),
    /// Claims `victim`'s signer slot with `attacker`'s public key and
    /// signature.
    Forged {
        victim: &'a MlDsaKey,
        attacker: &'a MlDsaKey,
    },
}

struct Setup {
    e: Env,
    token: Address,
    mldsa_verifier: Address,
    webauthn_verifier: Address,
    nonce: core::cell::Cell<i64>,
}

impl Setup {
    fn new() -> Self {
        let e = Env::default();
        e.ledger().set_sequence_number(100);
        let token = e.register_stellar_asset_contract_v2(Address::generate(&e)).address();
        let mldsa_verifier = e.register(MlDsaVerifier, ());
        let webauthn_verifier = e.register(WEBAUTHN_WASM, ());
        Self { e, token, mldsa_verifier, webauthn_verifier, nonce: core::cell::Cell::new(1) }
    }

    /// Deploys the audited account with `key` as its only signer, funded with
    /// 1,000 units.
    fn account(&self, key: &Key) -> Address {
        let signers = vec![&self.e, self.signer(key)];
        let id = self.e.register(account::WASM, (signers, Map::<Address, Val>::new(&self.e)));
        self.e.mock_all_auths();
        StellarAssetClient::new(&self.e, &self.token).mint(&id, &1_000);
        self.e.set_auths(&[]);
        id
    }

    fn signer(&self, key: &Key) -> Signer {
        match key {
            Key::MlDsa(k) | Key::Forged { victim: k, .. } => {
                Signer::External(self.mldsa_verifier.clone(), k.key_data(&self.e))
            }
            Key::Passkey(k) => Signer::External(
                self.webauthn_verifier.clone(),
                Bytes::from_slice(&self.e, k.verifying_key().to_encoded_point(false).as_bytes()),
            ),
        }
    }

    /// Installs an authorization entry for `account` over one contract call,
    /// signed by `keys` under the Default rule.
    fn authorize(
        &self,
        account: &Address,
        contract: &Address,
        fn_name: &str,
        args: Vec<Val>,
        keys: &[Key],
    ) {
        let e = &self.e;
        let nonce = self.nonce.replace(self.nonce.get() + 1);
        let signature_expiration_ledger = e.ledger().sequence() + 10;
        let root_invocation = SorobanAuthorizedInvocation {
            function: SorobanAuthorizedFunction::ContractFn(InvokeContractArgs {
                contract_address: contract.into(),
                function_name: ScSymbol(fn_name.try_into().unwrap()),
                args: args
                    .iter()
                    .map(|v| ScVal::try_from_val(e, &v).unwrap())
                    .collect::<std::vec::Vec<_>>()
                    .try_into()
                    .unwrap(),
            }),
            sub_invocations: std::vec![].try_into().unwrap(),
        };

        // The host's signature payload, then the account's digest over it:
        // sha256(payload || xdr(context_rule_ids)).
        let preimage = HashIdPreimage::SorobanAuthorization(HashIdPreimageSorobanAuthorization {
            network_id: Hash(e.ledger().network_id().to_array()),
            nonce,
            signature_expiration_ledger,
            invocation: root_invocation.clone(),
        });
        let payload: [u8; 32] = Sha256::digest(preimage.to_xdr(Limits::none()).unwrap()).into();
        let context_rule_ids = vec![e, DEFAULT_RULE];
        let mut bound = Bytes::from_array(e, &payload);
        bound.append(&context_rule_ids.clone().to_xdr(e));
        let digest = e.crypto().sha256(&bound).to_array();

        let mut signers = Map::new(e);
        for key in keys {
            let sig = match key {
                Key::MlDsa(k) | Key::Forged { attacker: k, .. } => {
                    sig_data(e, &k.public_key, &k.sign(&digest, CONTEXT))
                }
                Key::Passkey(k) => passkey_sig_data(e, k, &digest),
            };
            signers.set(self.signer(key), sig);
        }
        let signature: Val = AuthPayload { context_rule_ids, signers }.into_val(e);

        e.set_auths(&[SorobanAuthorizationEntry {
            credentials: SorobanCredentials::Address(SorobanAddressCredentials {
                address: account.into(),
                nonce,
                signature_expiration_ledger,
                signature: ScVal::try_from_val(e, &signature).unwrap(),
            }),
            root_invocation,
        }]);
    }

    /// Sends `amount` out of `account`, signed by `keys`. Returns whether the
    /// transfer went through, checking that the balance agrees.
    fn transfer(&self, account: &Address, amount: i128, keys: &[Key]) -> bool {
        self.transfer_signed_for(account, amount, amount, keys)
    }

    /// Like [`Self::transfer`], but the signatures cover `signed_amount`.
    fn transfer_signed_for(
        &self,
        account: &Address,
        amount: i128,
        signed_amount: i128,
        keys: &[Key],
    ) -> bool {
        let token = TokenClient::new(&self.e, &self.token);
        let to = Address::generate(&self.e);
        let args = (account.clone(), to.clone(), signed_amount).into_val(&self.e);
        self.authorize(account, &self.token, "transfer", args, keys);

        let before = token.balance(account);
        let ok = token.try_transfer(account, &to, &amount).is_ok();
        assert_eq!(token.balance(account), if ok { before - amount } else { before });
        assert_eq!(token.balance(&to), if ok { amount } else { 0 });
        ok
    }

    /// Adds `new` to the account's Default rule, signed by `keys`.
    fn add_signer(&self, account: &Address, new: &Key, keys: &[Key]) -> bool {
        let signers = vec![&self.e, self.signer(new)];
        let args = (DEFAULT_RULE, signers.clone()).into_val(&self.e);
        self.authorize(account, account, "batch_add_signer", args, keys);
        account::Client::new(&self.e, account).try_batch_add_signer(&DEFAULT_RULE, &signers).is_ok()
    }
}

/// A WebAuthn assertion over `digest`, as a browser would return it.
fn passkey_sig_data(e: &Env, key: &SigningKey, digest: &[u8; 32]) -> Bytes {
    let client_data = std::format!(
        r#"{{"type":"webauthn.get","challenge":"{}","origin":"https://example.com"}}"#,
        base64url(digest)
    );
    // rpIdHash (32) | flags: user present + verified | counter (4)
    let mut authenticator_data = [0u8; 37];
    authenticator_data[32] = 0x05;

    let mut message = authenticator_data.to_vec();
    message.extend_from_slice(&Sha256::digest(client_data.as_bytes()));
    let sig: P256Signature = key.sign_prehash(&Sha256::digest(&message)).unwrap();
    let sig = sig.normalize_s().unwrap_or(sig);

    WebAuthnSigData {
        signature: BytesN::from_array(e, &sig.to_bytes().into()),
        authenticator_data: Bytes::from_array(e, &authenticator_data),
        client_data: Bytes::from_slice(e, client_data.as_bytes()),
    }
    .to_xdr(e)
}

/// Unpadded base64url.
fn base64url(src: &[u8]) -> std::string::String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = std::string::String::new();
    for chunk in src.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[(n >> (18 - 6 * i) & 0x3f) as usize] as char);
        }
    }
    out
}

fn passkey() -> SigningKey {
    SigningKey::from_slice(&[33; 32]).unwrap()
}

#[test]
fn testdata_is_the_audited_build() {
    let hex = |wasm: &[u8]| -> std::string::String {
        Sha256::digest(wasm).iter().map(|b| std::format!("{b:02x}")).collect()
    };
    assert_eq!(hex(account::WASM), ACCOUNT_HASH);
    assert_eq!(hex(WEBAUTHN_WASM), WEBAUTHN_HASH);
}

#[test]
fn mldsa_only_account_transfers() {
    let s = Setup::new();
    let pq = MlDsaKey::from_seed([7; 32]);
    let account = s.account(&Key::MlDsa(&pq));
    assert!(s.transfer(&account, 100, &[Key::MlDsa(&pq)]));
}

#[test]
fn mldsa_only_account_rejects_other_key_and_no_signature() {
    let s = Setup::new();
    let pq = MlDsaKey::from_seed([7; 32]);
    let other = MlDsaKey::from_seed([8; 32]);
    let account = s.account(&Key::MlDsa(&pq));
    assert!(!s.transfer(&account, 100, &[Key::MlDsa(&other)]));
    assert!(!s.transfer(&account, 100, &[]));
}

#[test]
fn mldsa_only_account_rejects_forged_signature() {
    let s = Setup::new();
    let pq = MlDsaKey::from_seed([7; 32]);
    let attacker = MlDsaKey::from_seed([8; 32]);
    let account = s.account(&Key::MlDsa(&pq));
    assert!(!s.transfer(&account, 100, &[Key::Forged { victim: &pq, attacker: &attacker }]));
}

#[test]
fn mldsa_signature_does_not_authorize_a_different_amount() {
    let s = Setup::new();
    let pq = MlDsaKey::from_seed([7; 32]);
    let account = s.account(&Key::MlDsa(&pq));
    assert!(!s.transfer_signed_for(&account, 900, 100, &[Key::MlDsa(&pq)]));
}

/// The hybrid path: an existing passkey account adds an ML-DSA signer to its
/// Default rule. That rule has no policies, so both must then sign.
#[test]
fn passkey_account_adds_mldsa_and_then_needs_both() {
    let s = Setup::new();
    let (pk, pq) = (passkey(), MlDsaKey::from_seed([7; 32]));
    let account = s.account(&Key::Passkey(&pk));

    assert!(s.transfer(&account, 100, &[Key::Passkey(&pk)]));
    assert!(s.add_signer(&account, &Key::MlDsa(&pq), &[Key::Passkey(&pk)]));

    assert!(!s.transfer(&account, 100, &[Key::Passkey(&pk)]));
    assert!(!s.transfer(&account, 100, &[Key::MlDsa(&pq)]));
    assert!(s.transfer(&account, 100, &[Key::Passkey(&pk), Key::MlDsa(&pq)]));
}

#[test]
fn account_rejects_adding_the_same_mldsa_key_twice() {
    let s = Setup::new();
    let pq = MlDsaKey::from_seed([7; 32]);
    let account = s.account(&Key::MlDsa(&pq));
    assert!(!s.add_signer(&account, &Key::MlDsa(&pq), &[Key::MlDsa(&pq)]));
    // Control: the same call with a new key goes through.
    let other = MlDsaKey::from_seed([8; 32]);
    assert!(s.add_signer(&account, &Key::MlDsa(&other), &[Key::MlDsa(&pq)]));
}
