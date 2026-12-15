#![cfg(test)]
extern crate std;

use smart_account::{LatchSmartAccount, LatchSmartAccountClient};
use soroban_sdk::{
    auth::{Context, ContractContext},
    testutils::{Address as _, MuxedAddress as _},
    vec, Address, Env, IntoVal, Map, MuxedAddress, String, Symbol, TryFromVal, Val, Vec,
};
use stellar_accounts::smart_account::{AuthPayload, ContextRule, ContextRuleType, Signer};

use crate::{
    signerless_policy_map, DepositSweepPolicy, DepositSweepPolicyClient, SweepError,
    SweepInstallParams,
};

fn g_account(e: &Env) -> Address {
    // `Address::generate` builds a contract address. A muxed address's base is
    // a classic ed25519 account, which is the only `from` this policy accepts.
    MuxedAddress::generate(e).address()
}

fn rule_for(e: &Env, token: &Address, signers: Vec<Signer>) -> ContextRule {
    ContextRule {
        id: 1,
        context_type: ContextRuleType::CallContract(token.clone()),
        name: String::from_str(e, "sweep"),
        signers,
        signer_ids: Vec::new(e),
        policies: Vec::new(e),
        policy_ids: Vec::new(e),
        valid_until: None,
    }
}

fn transfer_from_context(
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

mod dummy_account {
    use soroban_sdk::{contract, contractimpl};

    /// Stand-in for a token SAC or any other contract address.
    #[contract]
    pub struct Dummy;

    #[contractimpl]
    impl Dummy {}
}

#[test]
fn enforce_accepts_transfer_from_into_the_account() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let from = g_account(&env);
    let rule = rule_for(&env, &token, Vec::new(&env));

    for amount in [0_i128, 1, -1, i128::MAX, i128::MIN] {
        client.enforce(
            &transfer_from_context(&env, &token, &account, &from, &account, amount),
            &Vec::new(&env),
            &rule,
            &account,
        );
    }
}

#[test]
#[should_panic(expected = "Error(Contract, #4108)")]
fn enforce_rejects_wrong_token() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let other = env.register(dummy_account::Dummy, ());
    let from = g_account(&env);
    let rule = rule_for(&env, &token, Vec::new(&env));
    client.enforce(
        &transfer_from_context(&env, &other, &account, &from, &account, 1),
        &Vec::new(&env),
        &rule,
        &account,
    );
}

#[test]
fn enforce_rejects_wrong_functions() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let from = g_account(&env);
    let rule = rule_for(&env, &token, Vec::new(&env));
    for name in ["transfer", "approve", "burn", "mint", "transfer_fro", "Transfer_from"] {
        let context = Context::Contract(ContractContext {
            contract: token.clone(),
            fn_name: Symbol::new(&env, name),
            args: vec![
                &env,
                account.into_val(&env),
                from.into_val(&env),
                account.into_val(&env),
                1_i128.into_val(&env),
            ],
        });
        let err = client
            .try_enforce(&context, &Vec::new(&env), &rule, &account)
            .expect_err("wrong function");
        assert_eq!(err.unwrap(), SweepError::WrongFunction.into());
    }
}

#[test]
#[should_panic(expected = "Error(Contract, #4104)")]
fn enforce_rejects_spender_not_account() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let from = g_account(&env);
    let rule = rule_for(&env, &token, Vec::new(&env));
    let other_spender = g_account(&env);
    client.enforce(
        &transfer_from_context(&env, &token, &other_spender, &from, &account, 5),
        &Vec::new(&env),
        &rule,
        &account,
    );
}

#[test]
#[should_panic(expected = "Error(Contract, #4106)")]
fn enforce_rejects_to_not_account() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let from = g_account(&env);
    let somewhere = g_account(&env);
    let rule = rule_for(&env, &token, Vec::new(&env));
    client.enforce(
        &transfer_from_context(&env, &token, &account, &from, &somewhere, 5),
        &Vec::new(&env),
        &rule,
        &account,
    );
}

#[test]
#[should_panic(expected = "Error(Contract, #4105)")]
fn enforce_rejects_contract_from() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let from = env.register(dummy_account::Dummy, ());
    let rule = rule_for(&env, &token, Vec::new(&env));
    client.enforce(
        &transfer_from_context(&env, &token, &account, &from, &account, 5),
        &Vec::new(&env),
        &rule,
        &account,
    );
}

#[test]
fn enforce_rejects_muxed_from_as_bad_args() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let rule = rule_for(&env, &token, Vec::new(&env));
    let muxed: Val = MuxedAddress::generate(&env).into_val(&env);
    // The underlying G would be a legal `from`. The muxed value itself must
    // not decode as that G and then pass.
    assert!(Address::try_from_val(&env, &muxed).is_err());
    let context = Context::Contract(ContractContext {
        contract: token.clone(),
        fn_name: Symbol::new(&env, "transfer_from"),
        args: vec![
            &env,
            account.into_val(&env),
            muxed,
            account.into_val(&env),
            1_i128.into_val(&env),
        ],
    });
    let err =
        client.try_enforce(&context, &Vec::new(&env), &rule, &account).expect_err("muxed from");
    assert_eq!(err.unwrap(), SweepError::BadArgs.into());
}

#[test]
#[should_panic]
fn address_from_str_rejects_muxed_prefix() {
    let env = Env::default();
    // `Address` accepts only G and C strkeys. An M prefix cannot be a
    // `transfer_from` argument on this SDK.
    let _ = Address::from_str(
        &env,
        "MAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    );
}

#[test]
#[should_panic(expected = "Error(Contract, #4103)")]
fn enforce_rejects_missing_arg() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let from = g_account(&env);
    let rule = rule_for(&env, &token, Vec::new(&env));
    let context = Context::Contract(ContractContext {
        contract: token,
        fn_name: Symbol::new(&env, "transfer_from"),
        args: vec![&env, account.into_val(&env), from.into_val(&env), account.into_val(&env)],
    });
    client.enforce(&context, &Vec::new(&env), &rule, &account);
}

#[test]
#[should_panic(expected = "Error(Contract, #4103)")]
fn enforce_rejects_extra_arg() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let from = g_account(&env);
    let rule = rule_for(&env, &token, Vec::new(&env));
    let context = Context::Contract(ContractContext {
        contract: token,
        fn_name: Symbol::new(&env, "transfer_from"),
        args: vec![
            &env,
            account.into_val(&env),
            from.into_val(&env),
            account.into_val(&env),
            1_i128.into_val(&env),
            1_u32.into_val(&env),
        ],
    });
    client.enforce(&context, &Vec::new(&env), &rule, &account);
}

#[test]
#[should_panic(expected = "Error(Contract, #4103)")]
fn enforce_rejects_non_i128_amount() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let from = g_account(&env);
    let rule = rule_for(&env, &token, Vec::new(&env));
    let context = Context::Contract(ContractContext {
        contract: token,
        fn_name: Symbol::new(&env, "transfer_from"),
        args: vec![
            &env,
            account.into_val(&env),
            from.into_val(&env),
            account.into_val(&env),
            Symbol::new(&env, "nope").into_val(&env),
        ],
    });
    client.enforce(&context, &Vec::new(&env), &rule, &account);
}

#[test]
#[should_panic(expected = "Error(Contract, #4101)")]
fn enforce_rejects_create_contract_context() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let rule = rule_for(&env, &token, Vec::new(&env));
    // A create-contract host context is not a token call. Build one through
    // the XDR the SDK accepts by using the account's own auth Context enum
    // variant via a minimal ContractExecutable path below... The variant is
    // constructed in the integration-free way: we only need some non-Contract
    // context. `CreateContractHostFn` requires a wasm hash; use the public
    // constructor.
    use soroban_sdk::{
        auth::{ContractExecutable, CreateContractHostFnContext},
        BytesN,
    };
    let context = Context::CreateContractHostFn(CreateContractHostFnContext {
        executable: ContractExecutable::Wasm(BytesN::from_array(&env, &[7_u8; 32])),
        salt: BytesN::from_array(&env, &[9_u8; 32]),
    });
    client.enforce(&context, &Vec::new(&env), &rule, &account);
}

#[test]
#[should_panic(expected = "Error(Contract, #4107)")]
fn enforce_rejects_default_rule() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let from = g_account(&env);
    let mut rule = rule_for(&env, &token, Vec::new(&env));
    rule.context_type = ContextRuleType::Default;
    client.enforce(
        &transfer_from_context(&env, &token, &account, &from, &account, 1),
        &Vec::new(&env),
        &rule,
        &account,
    );
}

#[test]
#[should_panic(expected = "Error(Contract, #4107)")]
fn install_rejects_default_rule() {
    let env = Env::default();
    env.mock_all_auths();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let mut rule = rule_for(&env, &token, Vec::new(&env));
    rule.context_type = ContextRuleType::Default;
    client.install(&SweepInstallParams::V1, &rule, &account);
}

#[test]
#[should_panic(expected = "Error(Contract, #4110)")]
fn install_rejects_rule_with_signers() {
    let env = Env::default();
    env.mock_all_auths();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let token = env.register(dummy_account::Dummy, ());
    let signer = Signer::Delegated(g_account(&env));
    let rule = rule_for(&env, &token, vec![&env, signer]);
    client.install(&SweepInstallParams::V1, &rule, &account);
}

#[test]
#[should_panic(expected = "Error(Contract, #4109)")]
fn install_rejects_non_contract_token() {
    let env = Env::default();
    env.mock_all_auths();
    let policy = env.register(DepositSweepPolicy, ());
    let client = DepositSweepPolicyClient::new(&env, &policy);
    let account = env.register(dummy_account::Dummy, ());
    let g = g_account(&env);
    let rule = rule_for(&env, &g, Vec::new(&env));
    client.install(&SweepInstallParams::V1, &rule, &account);
}

#[test]
fn install_params_do_not_carry_a_deposit_address() {
    let env = Env::default();
    let policy = env.register(DepositSweepPolicy, ());
    let map = signerless_policy_map(&env, &policy);
    let params = map.get(policy).unwrap();
    let decoded = SweepInstallParams::try_from_val(&env, &params).unwrap();
    assert_eq!(decoded, SweepInstallParams::V1);
    // The signed value is the unit variant, not an address. A G cannot be
    // decoded as the install params.
    let g = g_account(&env);
    let g_val: Val = g.into_val(&env);
    assert!(SweepInstallParams::try_from_val(&env, &g_val).is_err());
}

fn register_latch<'a>(env: &'a Env) -> (Address, LatchSmartAccountClient<'a>, Address) {
    env.mock_all_auths();
    let owner = Signer::Delegated(Address::generate(env));
    let signers = vec![env, owner];
    let policies: Map<Address, Val> = Map::new(env);
    let account = env.register(LatchSmartAccount, (signers, policies));
    let account_client = LatchSmartAccountClient::new(env, &account);
    let policy = env.register(DepositSweepPolicy, ());
    (account, account_client, policy)
}

fn attach(
    env: &Env,
    account_client: &LatchSmartAccountClient,
    policy: &Address,
    token: &Address,
) -> u32 {
    account_client
        .add_context_rule(
            &ContextRuleType::CallContract(token.clone()),
            &String::from_str(env, "sweep"),
            &None,
            &Vec::new(env),
            &signerless_policy_map(env, policy),
        )
        .id
}

#[test]
fn add_context_rule_on_existing_account_then_add_another_token() {
    let env = Env::default();
    let (_account, account_client, policy) = register_latch(&env);
    let usdc = env.register(dummy_account::Dummy, ());
    let xlm = env.register(dummy_account::Dummy, ());

    // The signed arguments are the token and `SweepInstallParams::V1`.
    // No deposit address is involved.
    assert_eq!(attach(&env, &account_client, &policy, &usdc), 1);
    assert_eq!(attach(&env, &account_client, &policy, &xlm), 2);
    assert_eq!(account_client.get_context_rules_count(), 3);

    let usdc_rule = account_client.get_context_rule(&1);
    assert_eq!(usdc_rule.context_type, ContextRuleType::CallContract(usdc.clone()));
    assert!(usdc_rule.signers.is_empty());
    assert_eq!(usdc_rule.policies, vec![&env, policy.clone()]);
    assert_eq!(usdc_rule.name, String::from_str(&env, "sweep"));

    let xlm_rule = account_client.get_context_rule(&2);
    assert_eq!(xlm_rule.context_type, ContextRuleType::CallContract(xlm.clone()));
    assert!(xlm_rule.signers.is_empty());

    // Admin rule is untouched.
    let admin = account_client.get_context_rule(&0);
    assert_eq!(admin.context_type, ContextRuleType::Default);
    assert_eq!(admin.signers.len(), 1);

    // Add EURC later. Previous rules stay.
    let eurc = env.register(dummy_account::Dummy, ());
    assert_eq!(attach(&env, &account_client, &policy, &eurc), 3);
    assert_eq!(
        account_client.get_context_rule(&3).context_type,
        ContextRuleType::CallContract(eurc)
    );
    assert_eq!(
        account_client.get_context_rule(&1).context_type,
        ContextRuleType::CallContract(usdc)
    );
    assert_eq!(account_client.get_context_rules_count(), 4);
}

#[test]
#[should_panic(expected = "Error(Contract, #3004)")]
fn account_rejects_signerless_rule_without_a_policy() {
    let env = Env::default();
    let (_account, account_client, _) = register_latch(&env);
    let token = env.register(dummy_account::Dummy, ());
    account_client.add_context_rule(
        &ContextRuleType::CallContract(token),
        &String::from_str(&env, "sweep"),
        &None,
        &Vec::new(&env),
        &Map::<Address, Val>::new(&env),
    );
}

#[test]
#[should_panic(expected = "Error(Contract, #3004)")]
fn account_rejects_removing_the_only_policy_on_a_sweep_rule() {
    let env = Env::default();
    let (_account, account_client, policy) = register_latch(&env);
    let token = env.register(dummy_account::Dummy, ());
    attach(&env, &account_client, &policy, &token);
    let policy_id = account_client.get_policy_id(&policy);
    account_client.remove_policy(&1, &policy_id);
}

fn auth_payload(env: &Env, rule_ids: Vec<u32>) -> AuthPayload {
    AuthPayload { signers: Map::new(env), context_rule_ids: rule_ids }
}

fn check(env: &Env, account: &Address, payload: &AuthPayload, contexts: &Vec<Context>) {
    env.as_contract(account, || {
        stellar_accounts::smart_account::do_check_auth(
            env,
            &env.crypto().sha256(&soroban_sdk::Bytes::from_array(env, &[1_u8; 32])),
            payload,
            contexts,
        )
        .unwrap();
    });
}

#[test]
fn signerless_sweep_authorizes_on_the_pinned_account() {
    let env = Env::default();
    let (account, account_client, policy) = register_latch(&env);
    let usdc = env.register(dummy_account::Dummy, ());
    let xlm = env.register(dummy_account::Dummy, ());
    attach(&env, &account_client, &policy, &usdc);
    attach(&env, &account_client, &policy, &xlm);

    let from = g_account(&env);
    let usdc_ctx = transfer_from_context(&env, &usdc, &account, &from, &account, i128::MAX);
    let xlm_ctx = transfer_from_context(&env, &xlm, &account, &from, &account, 0);
    // One authorization, two tokens, no signers. Rule 1 is USDC, rule 2 is
    // XLM. The admin rule is not selected.
    check(
        &env,
        &account,
        &auth_payload(&env, vec![&env, 1_u32, 2]),
        &vec![&env, usdc_ctx, xlm_ctx],
    );

    // The rule is still intact after a refused remove, and still authorizes.
    let still = account_client.get_context_rule(&1);
    assert_eq!(still.policies.len(), 1);
    assert!(still.signers.is_empty());
}

#[test]
#[should_panic(expected = "Error(Contract, #4102)")]
fn signerless_rule_rejects_transfer_and_approve() {
    let env = Env::default();
    let (account, account_client, policy) = register_latch(&env);
    let token = env.register(dummy_account::Dummy, ());
    attach(&env, &account_client, &policy, &token);
    let from = g_account(&env);
    let context = Context::Contract(ContractContext {
        contract: token,
        fn_name: Symbol::new(&env, "approve"),
        args: vec![
            &env,
            from.into_val(&env),
            account.into_val(&env),
            i128::MAX.into_val(&env),
            1_u32.into_val(&env),
        ],
    });
    check(&env, &account, &auth_payload(&env, vec![&env, 1_u32]), &vec![&env, context]);
}

#[test]
#[should_panic(expected = "Error(Contract, #3002)")]
fn wrong_token_rule_does_not_match() {
    let env = Env::default();
    let (account, account_client, policy) = register_latch(&env);
    let usdc = env.register(dummy_account::Dummy, ());
    let xlm = env.register(dummy_account::Dummy, ());
    attach(&env, &account_client, &policy, &usdc);
    attach(&env, &account_client, &policy, &xlm);
    let from = g_account(&env);
    // Rule 1 is USDC. An XLM call selected against it never reaches the policy.
    let context = transfer_from_context(&env, &xlm, &account, &from, &account, 1);
    check(&env, &account, &auth_payload(&env, vec![&env, 1_u32]), &vec![&env, context]);
}

#[test]
#[should_panic(expected = "Error(Contract, #4104)")]
fn signerless_rule_rejects_spender_mismatch() {
    let env = Env::default();
    let (account, account_client, policy) = register_latch(&env);
    let token = env.register(dummy_account::Dummy, ());
    attach(&env, &account_client, &policy, &token);
    let from = g_account(&env);
    let context = transfer_from_context(&env, &token, &from, &from, &account, 10);
    check(&env, &account, &auth_payload(&env, vec![&env, 1_u32]), &vec![&env, context]);
}

#[test]
#[should_panic(expected = "Error(Contract, #4105)")]
fn signerless_rule_rejects_contract_from() {
    let env = Env::default();
    let (account, account_client, policy) = register_latch(&env);
    let token = env.register(dummy_account::Dummy, ());
    let other = env.register(dummy_account::Dummy, ());
    attach(&env, &account_client, &policy, &token);
    let context = transfer_from_context(&env, &token, &account, &other, &account, 10);
    check(&env, &account, &auth_payload(&env, vec![&env, 1_u32]), &vec![&env, context]);
}

#[test]
#[should_panic(expected = "Error(Contract, #3002)")]
fn owner_rule_with_no_signature_does_not_sweep() {
    let env = Env::default();
    let (account, account_client, policy) = register_latch(&env);
    let token = env.register(dummy_account::Dummy, ());
    attach(&env, &account_client, &policy, &token);
    let from = g_account(&env);
    let context = transfer_from_context(&env, &token, &account, &from, &account, 10);
    // Rule 0 is the admin Default rule. It has a signer and no policy, so an
    // empty signer map cannot satisfy it. The sweep rule is the only signerless
    // path, and it was not selected.
    check(&env, &account, &auth_payload(&env, vec![&env, 0_u32]), &vec![&env, context]);
}

#[test]
fn sweep_rule_still_authorizes_after_refused_policy_removal() {
    let env = Env::default();
    let (account, account_client, policy) = register_latch(&env);
    let token = env.register(dummy_account::Dummy, ());
    attach(&env, &account_client, &policy, &token);
    let policy_id = account_client.get_policy_id(&policy);
    assert!(account_client.try_remove_policy(&1, &policy_id).is_err());
    let from = g_account(&env);
    check(
        &env,
        &account,
        &auth_payload(&env, vec![&env, 1_u32]),
        &vec![&env, transfer_from_context(&env, &token, &account, &from, &account, 3)],
    );
    assert_eq!(account_client.get_context_rule(&1).policies.len(), 1);
}
