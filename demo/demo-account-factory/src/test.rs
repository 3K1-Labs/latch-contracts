#![cfg(test)]

extern crate std;

use soroban_sdk::{
    contract, contractimpl,
    testutils::{Address as _, Events as _},
    Address, Bytes, BytesN, Env, Vec,
};

use super::*;

// ---------------------------------------------------------------------------
// Embed compiled dummy wasm so deploy_v2 can instantiate real contracts.
// To regenerate after changing dummy contracts:
//   stellar contract build --package dummy-account
//   stellar contract build --package dummy-singleton
//   cp target/wasm32v1-none/release/dummy_{account,singleton}.wasm \
//      contracts/factory-contract/testdata/
// ---------------------------------------------------------------------------
mod dummy_account {
    soroban_sdk::contractimport!(file = "testdata/dummy_account.wasm");
}

mod dummy_singleton {
    soroban_sdk::contractimport!(file = "testdata/dummy_singleton.wasm");
}

// The real smart account (stellar-accounts 0.7.2), as archived for testnet, so
// one test can read back which verifier each signer was given.
mod smart_account {
    soroban_sdk::contractimport!(
        file = "../../deployments/artifacts/\
                smart_account-85f4e1d77f4f9efab5e8b3effb6d10719951d2355337ba459bc9593fb36fae18/\
                smart_account.wasm"
    );
}

// ---------------------------------------------------------------------------
// Test helpers
// ---------------------------------------------------------------------------

/// Full factory setup with real wasm for create_account tests.
/// Returns the client and the pre-deployed singleton addresses so tests
/// can assert against them directly.
struct FactorySetup<'a> {
    client: ContractClient<'a>,
    ed25519_verifier: Address,
    webauthn_verifier: Address,
    mldsa_verifier: Address,
    threshold_policy: Address,
}

fn install_factory(env: &Env) -> FactorySetup<'_> {
    let account_hash = env.deployer().upload_contract_wasm(dummy_account::WASM);

    let ed25519_verifier = env.register(dummy_singleton::WASM, ());
    let webauthn_verifier = env.register(dummy_singleton::WASM, ());
    let mldsa_verifier = env.register(dummy_singleton::WASM, ());
    let threshold_policy = env.register(dummy_singleton::WASM, ());

    let contract_id = env.register(
        Contract,
        (
            account_hash,
            ed25519_verifier.clone(),
            webauthn_verifier.clone(),
            mldsa_verifier.clone(),
            threshold_policy.clone(),
        ),
    );

    FactorySetup {
        client: ContractClient::new(env, &contract_id),
        ed25519_verifier,
        webauthn_verifier,
        mldsa_verifier,
        threshold_policy,
    }
}

/// Stub factory with fake addresses — for validation-only tests that never
/// call create_account and don't need real deployed singletons.
fn install_factory_stub(env: &Env) -> ContractClient<'_> {
    let zero_hash = BytesN::from_array(env, &[0; 32]);
    let singleton = env.register(dummy_singleton::WASM, ());

    let contract_id = env.register(
        Contract,
        (zero_hash, singleton.clone(), singleton.clone(), singleton.clone(), singleton),
    );

    ContractClient::new(env, &contract_id)
}

fn ed25519_signer(env: &Env, byte: u8) -> ExternalSignerInit {
    ExternalSignerInit {
        signer_kind: SignerKind::Ed25519,
        key_data: Bytes::from_array(env, &[byte; 32]),
    }
}

fn webauthn_signer(env: &Env, byte: u8) -> ExternalSignerInit {
    let mut raw = [byte; 100]; // >65 bytes, 0x04 prefix
    raw[0] = 0x04;
    ExternalSignerInit { signer_kind: SignerKind::WebAuthn, key_data: Bytes::from_array(env, &raw) }
}

fn mldsa_signer(env: &Env, byte: u8) -> ExternalSignerInit {
    // sha256(public_key) commitment: 32 bytes.
    ExternalSignerInit {
        signer_kind: SignerKind::MlDsa65,
        key_data: Bytes::from_array(env, &[byte; 32]),
    }
}

fn ext_mldsa_signer(env: &Env, byte: u8) -> AccountSignerInit {
    AccountSignerInit::External(mldsa_signer(env, byte))
}

fn delegated_signer(env: &Env) -> AccountSignerInit {
    AccountSignerInit::Delegated(Address::generate(env))
}

fn ext_ed25519_signer(env: &Env, byte: u8) -> AccountSignerInit {
    AccountSignerInit::External(ed25519_signer(env, byte))
}

fn ext_webauthn_signer(env: &Env, byte: u8) -> AccountSignerInit {
    AccountSignerInit::External(webauthn_signer(env, byte))
}

// ---------------------------------------------------------------------------
// Address derivation — get_account_address
// ---------------------------------------------------------------------------

#[test]
fn same_params_same_address() {
    let env = Env::default();
    let client = install_factory_stub(&env);

    let params = AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_ed25519_signer(&env, 7)],
        threshold: None,
        account_salt: BytesN::from_array(&env, &[9; 32]),
    };

    assert_eq!(client.get_account_address(&params), client.get_account_address(&params));
}

#[test]
fn constructor_rejects_undeployed_singletons() {
    let env = Env::default();
    let zero_hash = BytesN::from_array(&env, &[0; 32]);
    let fake = Address::generate(&env);

    // env.register() runs the constructor synchronously and panics if it
    // panics — there is no try_register() in Soroban test utils. This is
    // the only case in the test suite where catch_unwind is unavoidable:
    // constructor-level failures cannot be caught with try_* client methods
    // because no client exists until registration succeeds.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.register(Contract, (zero_hash, fake.clone(), fake.clone(), fake.clone(), fake.clone()));
    }));

    assert!(result.is_err());
}

#[test]
fn signer_order_does_not_change_address() {
    let env = Env::default();
    let client = install_factory_stub(&env);

    let signer_a = ext_ed25519_signer(&env, 1);
    let signer_b = ext_webauthn_signer(&env, 2);
    let salt = BytesN::from_array(&env, &[3; 32]);

    let addr_1 = client.get_account_address(&AccountInitParams {
        signers: soroban_sdk::vec![&env, signer_a.clone(), signer_b.clone()],
        threshold: Some(2),
        account_salt: salt.clone(),
    });
    let addr_2 = client.get_account_address(&AccountInitParams {
        signers: soroban_sdk::vec![&env, signer_b, signer_a],
        threshold: Some(2),
        account_salt: salt,
    });

    assert_eq!(addr_1, addr_2);
}

#[test]
fn account_salt_changes_address() {
    let env = Env::default();
    let client = install_factory_stub(&env);

    let signers = soroban_sdk::vec![&env, ext_ed25519_signer(&env, 5)];

    let addr_1 = client.get_account_address(&AccountInitParams {
        signers: signers.clone(),
        threshold: None,
        account_salt: BytesN::from_array(&env, &[1; 32]),
    });
    let addr_2 = client.get_account_address(&AccountInitParams {
        signers,
        threshold: None,
        account_salt: BytesN::from_array(&env, &[2; 32]),
    });

    assert_ne!(addr_1, addr_2);
}

#[test]
fn different_key_data_changes_address() {
    let env = Env::default();
    let client = install_factory_stub(&env);

    let salt = BytesN::from_array(&env, &[5; 32]);

    let addr_1 = client.get_account_address(&AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_ed25519_signer(&env, 1)],
        threshold: None,
        account_salt: salt.clone(),
    });
    let addr_2 = client.get_account_address(&AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_ed25519_signer(&env, 2)],
        threshold: None,
        account_salt: salt,
    });

    assert_ne!(addr_1, addr_2);
}

// ---------------------------------------------------------------------------
// Validation — all rejection cases
// ---------------------------------------------------------------------------

#[test]
fn duplicate_signers_are_rejected() {
    let env = Env::default();
    let client = install_factory_stub(&env);
    let signer = ext_ed25519_signer(&env, 9);

    assert!(client
        .try_get_account_address(&AccountInitParams {
            signers: soroban_sdk::vec![&env, signer.clone(), signer],
            threshold: Some(2),
            account_salt: BytesN::from_array(&env, &[7; 32]),
        })
        .is_err());
}

#[test]
fn multisig_requires_explicit_threshold() {
    let env = Env::default();
    let client = install_factory_stub(&env);

    assert!(client
        .try_get_account_address(&AccountInitParams {
            signers: soroban_sdk::vec![
                &env,
                ext_ed25519_signer(&env, 1),
                ext_ed25519_signer(&env, 2)
            ],
            threshold: None,
            account_salt: BytesN::from_array(&env, &[8; 32]),
        })
        .is_err());
}

#[test]
fn threshold_zero_is_rejected() {
    let env = Env::default();
    let client = install_factory_stub(&env);

    assert!(client
        .try_get_account_address(&AccountInitParams {
            signers: soroban_sdk::vec![
                &env,
                ext_ed25519_signer(&env, 1),
                ext_ed25519_signer(&env, 2)
            ],
            threshold: Some(0),
            account_salt: BytesN::from_array(&env, &[1; 32]),
        })
        .is_err());
}

#[test]
fn threshold_above_signer_count_is_rejected() {
    let env = Env::default();
    let client = install_factory_stub(&env);

    assert!(client
        .try_get_account_address(&AccountInitParams {
            signers: soroban_sdk::vec![
                &env,
                ext_ed25519_signer(&env, 1),
                ext_ed25519_signer(&env, 2)
            ],
            threshold: Some(3),
            account_salt: BytesN::from_array(&env, &[2; 32]),
        })
        .is_err());
}

#[test]
fn invalid_ed25519_key_is_rejected() {
    let env = Env::default();
    let client = install_factory_stub(&env);

    assert!(client
        .try_get_account_address(&AccountInitParams {
            signers: soroban_sdk::vec![
                &env,
                AccountSignerInit::External(ExternalSignerInit {
                    signer_kind: SignerKind::Ed25519,
                    key_data: Bytes::from_array(&env, &[1u8; 31]),
                })
            ],
            threshold: None,
            account_salt: BytesN::from_array(&env, &[6; 32]),
        })
        .is_err());
}

#[test]
fn invalid_webauthn_key_is_rejected() {
    let env = Env::default();
    let client = install_factory_stub(&env);

    let mut raw = [1u8; 65];
    raw[0] = 0x04;

    assert!(client
        .try_get_account_address(&AccountInitParams {
            signers: soroban_sdk::vec![
                &env,
                AccountSignerInit::External(ExternalSignerInit {
                    signer_kind: SignerKind::WebAuthn,
                    key_data: Bytes::from_array(&env, &raw),
                })
            ],
            threshold: None,
            account_salt: BytesN::from_array(&env, &[8; 32]),
        })
        .is_err());
}

// ---------------------------------------------------------------------------
// Config queries — get_verifier, get_threshold_policy
// ---------------------------------------------------------------------------

#[test]
fn get_verifier_returns_stored_addresses() {
    let env = Env::default();
    let setup = install_factory(&env);

    assert_eq!(setup.client.get_verifier(&SignerKind::Ed25519), setup.ed25519_verifier);
    assert_eq!(setup.client.get_verifier(&SignerKind::WebAuthn), setup.webauthn_verifier);
    assert_eq!(setup.client.get_verifier(&SignerKind::MlDsa65), setup.mldsa_verifier);
}

#[test]
fn get_threshold_policy_returns_stored_address() {
    let env = Env::default();
    let setup = install_factory(&env);

    assert_eq!(setup.client.get_threshold_policy(), setup.threshold_policy);
}

#[test]
fn each_verifier_address_is_distinct() {
    let env = Env::default();
    let setup = install_factory(&env);

    assert_ne!(setup.ed25519_verifier, setup.webauthn_verifier);
    assert_ne!(setup.ed25519_verifier, setup.mldsa_verifier);
    assert_ne!(setup.webauthn_verifier, setup.mldsa_verifier);
}

// ---------------------------------------------------------------------------
// create_account — full deployment path
// ---------------------------------------------------------------------------

#[test]
fn create_account_deploys_at_precomputed_address() {
    let env = Env::default();
    let setup = install_factory(&env);

    let params = AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_ed25519_signer(&env, 1)],
        threshold: None,
        account_salt: BytesN::from_array(&env, &[10; 32]),
    };

    let expected = setup.client.get_account_address(&params);
    let actual = setup.client.create_account(&params);

    assert_eq!(expected, actual);
}

#[test]
fn create_account_deploys_contract_at_address() {
    let env = Env::default();
    let setup = install_factory(&env);

    let params = AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_ed25519_signer(&env, 2)],
        threshold: None,
        account_salt: BytesN::from_array(&env, &[11; 32]),
    };

    let account = setup.client.create_account(&params);

    assert!(account.executable().is_some());
}

#[test]
fn create_account_emits_account_created_event() {
    let env = Env::default();
    let setup = install_factory(&env);

    let params = AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_ed25519_signer(&env, 3)],
        threshold: None,
        account_salt: BytesN::from_array(&env, &[12; 32]),
    };

    setup.client.create_account(&params);

    assert_eq!(env.events().all().events().len(), 1);
}

#[test]
fn create_account_is_idempotent() {
    let env = Env::default();
    let setup = install_factory(&env);

    let params = AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_ed25519_signer(&env, 4)],
        threshold: None,
        account_salt: BytesN::from_array(&env, &[13; 32]),
    };

    let addr_1 = setup.client.create_account(&params);
    // first call: account is new, event emitted
    assert_eq!(env.events().all().events().len(), 1);

    let addr_2 = setup.client.create_account(&params);
    // second call: account already exists, returns early — no event
    assert_eq!(addr_1, addr_2);
    assert_eq!(env.events().all().events().len(), 0);
}

#[test]
fn create_account_with_webauthn_signer() {
    let env = Env::default();
    let setup = install_factory(&env);

    let params = AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_webauthn_signer(&env, 6)],
        threshold: None,
        account_salt: BytesN::from_array(&env, &[31; 32]),
    };

    let expected = setup.client.get_account_address(&params);
    let actual = setup.client.create_account(&params);

    assert_eq!(expected, actual);
    assert!(actual.executable().is_some());
}

#[test]
fn create_account_multisig_deploys_at_precomputed_address() {
    let env = Env::default();
    let setup = install_factory(&env);

    let params = AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_ed25519_signer(&env, 1), ext_ed25519_signer(&env, 2)],
        threshold: Some(2),
        account_salt: BytesN::from_array(&env, &[15; 32]),
    };

    let expected = setup.client.get_account_address(&params);
    let actual = setup.client.create_account(&params);

    assert_eq!(expected, actual);
    assert!(actual.executable().is_some());
}

#[test]
fn create_account_mixed_signers_multisig() {
    let env = Env::default();
    let setup = install_factory(&env);

    let params = AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_ed25519_signer(&env, 1), ext_webauthn_signer(&env, 3)],
        threshold: Some(2),
        account_salt: BytesN::from_array(&env, &[32; 32]),
    };

    let expected = setup.client.get_account_address(&params);
    let actual = setup.client.create_account(&params);

    assert_eq!(expected, actual);
    assert!(actual.executable().is_some());
}

#[test]
fn delegated_signer_changes_address() {
    let env = Env::default();
    let client = install_factory_stub(&env);

    let addr_1 = client.get_account_address(&AccountInitParams {
        signers: soroban_sdk::vec![&env, delegated_signer(&env)],
        threshold: None,
        account_salt: BytesN::from_array(&env, &[40; 32]),
    });
    let addr_2 = client.get_account_address(&AccountInitParams {
        signers: soroban_sdk::vec![&env, delegated_signer(&env)],
        threshold: None,
        account_salt: BytesN::from_array(&env, &[40; 32]),
    });

    assert_ne!(addr_1, addr_2);
}

#[test]
fn create_account_with_delegated_signer() {
    let env = Env::default();
    let setup = install_factory(&env);
    let delegated = delegated_signer(&env);

    let params = AccountInitParams {
        signers: soroban_sdk::vec![&env, delegated],
        threshold: None,
        account_salt: BytesN::from_array(&env, &[41; 32]),
    };

    let expected = setup.client.get_account_address(&params);
    let actual = setup.client.create_account(&params);

    assert_eq!(expected, actual);
    assert!(actual.executable().is_some());
}

#[test]
fn create_account_with_delegated_and_external_multisig() {
    let env = Env::default();
    let setup = install_factory(&env);

    let params = AccountInitParams {
        signers: soroban_sdk::vec![&env, delegated_signer(&env), ext_webauthn_signer(&env, 9)],
        threshold: Some(2),
        account_salt: BytesN::from_array(&env, &[42; 32]),
    };

    let expected = setup.client.get_account_address(&params);
    let actual = setup.client.create_account(&params);

    assert_eq!(expected, actual);
    assert!(actual.executable().is_some());
}

// ---------------------------------------------------------------------------
// ML-DSA-65 signers (the one addition over the audit-v1 factory)
// ---------------------------------------------------------------------------

#[test]
fn constructor_rejects_undeployed_mldsa_verifier() {
    let env = Env::default();
    let zero_hash = BytesN::from_array(&env, &[0; 32]);
    let real = env.register(dummy_singleton::WASM, ());
    let fake = Address::generate(&env);

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        env.register(Contract, (zero_hash, real.clone(), real.clone(), fake.clone(), real.clone()));
    }));

    assert!(result.is_err());
}

#[test]
fn invalid_mldsa_key_is_rejected() {
    let env = Env::default();
    let client = install_factory_stub(&env);

    // A raw 1,952-byte public key, or anything but a 32-byte commitment, is
    // refused.
    for len in [0usize, 31, 33, 1952] {
        let res = client.try_get_account_address(&AccountInitParams {
            signers: soroban_sdk::vec![
                &env,
                AccountSignerInit::External(ExternalSignerInit {
                    signer_kind: SignerKind::MlDsa65,
                    key_data: Bytes::from_slice(&env, &std::vec![1u8; len]),
                })
            ],
            threshold: None,
            account_salt: BytesN::from_array(&env, &[8; 32]),
        });
        assert_eq!(res, Err(Ok(FactoryError::InvalidMlDsaKey.into())), "len {len}");
    }
}

#[test]
fn mldsa_and_ed25519_with_same_key_bytes_get_different_addresses() {
    let env = Env::default();
    let client = install_factory_stub(&env);
    let salt = BytesN::from_array(&env, &[5; 32]);

    let ed = client.get_account_address(&AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_ed25519_signer(&env, 1)],
        threshold: None,
        account_salt: salt.clone(),
    });
    let pq = client.get_account_address(&AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_mldsa_signer(&env, 1)],
        threshold: None,
        account_salt: salt,
    });

    assert_ne!(ed, pq);
}

#[test]
fn duplicate_mldsa_signers_are_rejected() {
    let env = Env::default();
    let client = install_factory_stub(&env);

    let res = client.try_get_account_address(&AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_mldsa_signer(&env, 3), ext_mldsa_signer(&env, 3)],
        threshold: Some(1),
        account_salt: BytesN::from_array(&env, &[3; 32]),
    });
    assert_eq!(res, Err(Ok(FactoryError::DuplicateSigner.into())));
}

#[test]
fn create_account_with_mldsa_signer() {
    let env = Env::default();
    let setup = install_factory(&env);

    let params = AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_mldsa_signer(&env, 6)],
        threshold: None,
        account_salt: BytesN::from_array(&env, &[33; 32]),
    };

    let expected = setup.client.get_account_address(&params);
    let actual = setup.client.create_account(&params);

    assert_eq!(expected, actual);
    assert!(actual.executable().is_some());
}

#[test]
fn create_account_passkey_and_mldsa_multisig() {
    let env = Env::default();
    let setup = install_factory(&env);

    let params = AccountInitParams {
        signers: soroban_sdk::vec![&env, ext_webauthn_signer(&env, 6), ext_mldsa_signer(&env, 6)],
        threshold: Some(2),
        account_salt: BytesN::from_array(&env, &[34; 32]),
    };

    assert_eq!(setup.client.get_account_address(&params), setup.client.create_account(&params));
}

/// Verifier stand-in with the canonicalization calls the real account makes
/// at construction (the real ML-DSA verifier needs soroban-sdk 30).
#[contract]
struct StubVerifier;

#[contractimpl]
impl StubVerifier {
    pub fn canonicalize_key(_e: Env, key_data: Bytes) -> Bytes {
        key_data
    }

    pub fn batch_canonicalize_key(_e: Env, key_data: Vec<Bytes>) -> Vec<Bytes> {
        key_data
    }
}

/// With the real smart account: the ML-DSA signer lands on the Default rule
/// with the factory's ML-DSA verifier and the 32-byte commitment unchanged.
#[test]
fn real_account_gets_mldsa_verifier() {
    let env = Env::default();
    let account_hash = env.deployer().upload_contract_wasm(smart_account::WASM);
    let singleton = env.register(dummy_singleton::WASM, ());
    let mldsa_verifier = env.register(StubVerifier, ());
    let factory = env.register(
        Contract,
        (account_hash, singleton.clone(), singleton.clone(), mldsa_verifier.clone(), singleton),
    );
    let client = ContractClient::new(&env, &factory);

    let key_data = Bytes::from_array(&env, &[0xab; 32]);
    let account = client.create_account(&AccountInitParams {
        signers: soroban_sdk::vec![
            &env,
            AccountSignerInit::External(ExternalSignerInit {
                signer_kind: SignerKind::MlDsa65,
                key_data: key_data.clone(),
            })
        ],
        threshold: None,
        account_salt: BytesN::from_array(&env, &[35; 32]),
    });

    let rule = smart_account::Client::new(&env, &account).get_context_rule(&0);
    assert_eq!(rule.signers.len(), 1);
    assert_eq!(
        rule.signers.get(0).unwrap(),
        smart_account::Signer::External(mldsa_verifier, key_data)
    );
}
