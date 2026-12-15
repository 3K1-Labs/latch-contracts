#![cfg(test)]
extern crate std;

use deposit_sweep_policy::{DepositSweepPolicy, SweepInstallParams};
use smart_account::{LatchSmartAccount, LatchSmartAccountClient};
use soroban_sdk::{
    auth::{Context, ContractContext},
    contract, contractimpl,
    testutils::{Address as _, MuxedAddress as _},
    vec, Address, Env, IntoVal, Map, MuxedAddress, Symbol, TryFromVal, Val, Vec,
};
use stellar_accounts::smart_account::{AuthPayload, ContextRuleType, Signer};

use crate::{DepositSweepInstaller, DepositSweepInstallerClient, InstallerError, MAX_TOKENS};

#[contract]
struct Dummy;

#[contractimpl]
impl Dummy {}

fn g_account(e: &Env) -> Address {
    MuxedAddress::generate(e).address()
}

struct Fixture<'a> {
    env: Env,
    account: Address,
    account_client: LatchSmartAccountClient<'a>,
    installer: DepositSweepInstallerClient<'a>,
    policy: Address,
}

fn fixture() -> Fixture<'static> {
    // Clients borrow the Env. Keep the Env inside the struct and reborrow
    // through a leaked box so the returned clients share its lifetime.
    // The test process is short; the leak is one Env per test.
    let env = std::boxed::Box::leak(std::boxed::Box::new(Env::default()));
    env.mock_all_auths();
    let signers = vec![env, Signer::Delegated(Address::generate(env))];
    let policies: Map<Address, Val> = Map::new(env);
    let account = env.register(LatchSmartAccount, (signers, policies));
    let account_client = LatchSmartAccountClient::new(env, &account);
    let installer_id = env.register(DepositSweepInstaller, ());
    let installer = DepositSweepInstallerClient::new(env, &installer_id);
    let policy = env.register(DepositSweepPolicy, ());
    Fixture { env: env.clone(), account, account_client, installer, policy }
}

fn transfer_from(
    e: &Env,
    token: &Address,
    spender: &Address,
    from: &Address,
    to: &Address,
    amount: i128,
) -> Context {
    Context::Contract(ContractContext {
        contract: token.clone(),
        fn_name: Symbol::new(e, "transfer_from"),
        args: vec![e, spender.into_val(e), from.into_val(e), to.into_val(e), amount.into_val(e)],
    })
}

#[test]
fn v1_symbol_is_the_policy_install_param() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let map = deposit_sweep_policy::signerless_policy_map(&env, &policy);
    let val = map.get(policy).unwrap();
    assert_eq!(SweepInstallParams::try_from_val(&env, &val).unwrap(), SweepInstallParams::V1);
    let g: Val = g_account(&env).into_val(&env);
    assert!(SweepInstallParams::try_from_val(&env, &g).is_err());
}

#[test]
fn install_rules_then_add_a_token() {
    let Fixture { env, account, account_client, installer, policy } = fixture();
    let usdc = env.register(Dummy, ());
    let xlm = env.register(Dummy, ());
    let ids = installer.install_rules(&account, &policy, &vec![&env, usdc.clone(), xlm.clone()]);
    assert_eq!(ids, vec![&env, 1_u32, 2]);

    let usdc_rule = account_client.get_context_rule(&1);
    assert_eq!(usdc_rule.context_type, ContextRuleType::CallContract(usdc.clone()));
    assert!(usdc_rule.signers.is_empty());
    assert_eq!(usdc_rule.policies, vec![&env, policy.clone()]);

    let eurc = env.register(Dummy, ());
    let added = installer.install_rules(&account, &policy, &vec![&env, eurc.clone()]);
    assert_eq!(added, vec![&env, 3_u32]);
    assert_eq!(account_client.get_context_rule(&1).policies.len(), 1);
    assert_eq!(
        account_client.get_context_rule(&3).context_type,
        ContextRuleType::CallContract(eurc)
    );

    let from = g_account(&env);
    let contexts = vec![
        &env,
        transfer_from(&env, &xlm, &account, &from, &account, 0),
        transfer_from(&env, &usdc, &account, &from, &account, i128::MAX),
    ];
    // Rules in the order of the second sweep pair: xlm is rule 2, usdc is rule 1.
    let payload = AuthPayload { signers: Map::new(&env), context_rule_ids: vec![&env, 2_u32, 1] };
    env.as_contract(&account, || {
        stellar_accounts::smart_account::do_check_auth(
            &env,
            &env.crypto().sha256(&soroban_sdk::Bytes::from_array(&env, &[2_u8; 32])),
            &payload,
            &contexts,
        )
        .unwrap();
    });
}

#[test]
fn install_rules_rejects_bad_token_lists() {
    let Fixture { env, account, installer, policy, .. } = fixture();
    let err = installer.try_install_rules(&account, &policy, &Vec::new(&env)).expect_err("empty");
    assert_eq!(err.unwrap(), InstallerError::InvalidTokenList.into());

    let token = env.register(Dummy, ());
    let err = installer
        .try_install_rules(&account, &policy, &vec![&env, token.clone(), token])
        .expect_err("duplicate");
    assert_eq!(err.unwrap(), InstallerError::DuplicateToken.into());

    let err = installer
        .try_install_rules(&account, &policy, &vec![&env, g_account(&env)])
        .expect_err("g token");
    assert_eq!(err.unwrap(), InstallerError::TokenNotContract.into());

    let mut tokens = Vec::new(&env);
    for _ in 0..=MAX_TOKENS {
        tokens.push_back(env.register(Dummy, ()));
    }
    let err = installer.try_install_rules(&account, &policy, &tokens).expect_err("too many");
    assert_eq!(err.unwrap(), InstallerError::InvalidTokenList.into());
}
