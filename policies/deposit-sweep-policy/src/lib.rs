//! Signerless deposit-sweep policy for a Latch smart account.
//!
//! Attach one rule per token, each `CallContract(<token SAC>)` with an empty
//! signer list and this policy. `enforce` then allows exactly
//! `transfer_from(spender = account, from = classic G, to = account, amount)`.
//! Anything else fails with its own error code in the 4100 range.
//!
//! This is the simple variant of ADR-0031. There is no registered `from`
//! address and no `rotate`. Any classic account that has approved the smart
//! account can be swept into that account, for as long as its own allowance
//! lives, including older epochs. The allowance is the gate. Contract
//! addresses are rejected so a later pull-payment cannot be triggered through
//! a sweep rule.
//!
//! # One passkey prompt
//!
//! The owner-authorized install is `deposit-sweep-installer::install_rules`,
//! a separate contract. It has to be separate: Soroban rejects re-entering
//! this contract, and `add_context_rule` calls back into `install`. The
//! relayer (or anyone) submits `install_rules`; the smart account authorizes
//! it. The arguments are the account, this policy, and the token contracts.
//! A deposit G is not an argument, so the passkey challenge can be simulated
//! and signed before that G exists. Calling it again with a new token adds
//! one more rule ("add a token to an existing wallet") and does not touch the
//! rules already there.
//!
//! The same install happens when the owner calls `add_context_rule` directly
//! with an empty signer list and [`signerless_policy_map`]. One direct call
//! is one prompt for one token. The installer is what keeps several tokens
//! inside one authorization tree.
//!
//! # No storage
//!
//! The simple variant stores nothing. `enforce` is a pure check, so a lapsed
//! TTL cannot brick a sweep. `install` and `uninstall` authenticate the
//! account and check the rule shape, then return. The account's own
//! rule-to-policy list is what attaches the policy. OpenZeppelin's policy
//! docs say `uninstall` should panic when nothing is stored; that panic exists
//! to avoid skipping a cleanup. There is nothing to clean up here, so
//! uninstall is idempotent. The account calls it via `try_uninstall`.
//!
//! # Why `enforce` does not call `require_auth`
//!
//! OpenZeppelin's guideline says `enforce` should call
//! `smart_account.require_auth()`, so a policy that writes storage cannot be
//! driven by a stranger. This policy writes nothing on the enforce path. The
//! account calls `enforce` from `__check_auth`, and a nested `require_auth`
//! there would demand a signer on the rule that exists in order to have none.
//! A direct call to `enforce` authorizes nothing: only the token contract
//! moves funds, and only after the account's `__check_auth` accepts the call.
#![no_std]

pub use deposit_sweep_common::{signerless_policy_map, SweepInstallParams};
use soroban_sdk::{
    auth::{Context, ContractContext},
    contract, contracterror, contractevent, contractimpl, panic_with_error, Address, Bytes, Env,
    Symbol, TryFromVal, Vec,
};
use stellar_accounts::{
    policies::Policy,
    smart_account::{ContextRule, ContextRuleType, Signer},
};

/// Classic (ed25519) strkeys and contract strkeys are both 56 characters.
const STRKEY_LEN: u32 = 56;
const STRKEY_ACCOUNT: u8 = b'G';
const STRKEY_CONTRACT: u8 = b'C';

/// Error codes for the deposit-sweep policy.
///
/// 4100 is reserved and unused. The strict (registered-`from`) PoC used it for
/// `NotInstalled`. This variant has no install state, and the remaining codes
/// keep the PoC's numbering. 4105 is `FromNotClassicAccount` instead of the
/// PoC's `FromNotDeposit`.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum SweepError {
    /// The context is not a contract call.
    NotAContractCall = 4101,
    /// The function is not `transfer_from`.
    WrongFunction = 4102,
    /// `transfer_from` does not have exactly four decodable arguments
    /// `(spender, from, to, amount: i128)`.
    BadArgs = 4103,
    /// `spender` is not the smart account this policy is enforcing for.
    SpenderNotAccount = 4104,
    /// `from` is not a classic G (ed25519) account. Contract addresses fail
    /// here. A value that does not decode as an `Address` fails as
    /// [`SweepError::BadArgs`] instead.
    FromNotClassicAccount = 4105,
    /// `to` is not the smart account.
    ToNotAccount = 4106,
    /// The rule is not `CallContract(<token>)`. `Default` and `CreateContract`
    /// rules are refused.
    NotCallContractRule = 4107,
    /// The called contract is not the token on the rule.
    WrongTarget = 4108,
    /// A token address is not a contract (SAC addresses are contracts).
    TokenNotContract = 4109,
    /// The rule carries signers. A sweep rule is signerless; signers on a
    /// policy-bearing rule are not required by the account, so accepting them
    /// would not mean what an installer expects.
    SignersNotAllowed = 4110,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct SweepRuleInstalled {
    #[topic]
    pub smart_account: Address,
    pub context_rule_id: u32,
    pub token: Address,
}

#[contractevent]
#[derive(Clone, Debug)]
pub struct SweepRuleUninstalled {
    #[topic]
    pub smart_account: Address,
    pub context_rule_id: u32,
}

#[contract]
pub struct DepositSweepPolicy;

fn strkey_prefix(address: &Address) -> Option<u8> {
    let bytes: Bytes = address.to_string().to_bytes();
    if bytes.len() != STRKEY_LEN {
        return None;
    }
    bytes.get(0)
}

fn is_classic_account(address: &Address) -> bool {
    strkey_prefix(address) == Some(STRKEY_ACCOUNT)
}

fn is_contract_address(address: &Address) -> bool {
    strkey_prefix(address) == Some(STRKEY_CONTRACT)
}

fn call_contract_token(e: &Env, context_rule: &ContextRule) -> Address {
    match &context_rule.context_type {
        ContextRuleType::CallContract(token) => token.clone(),
        _ => panic_with_error!(e, SweepError::NotCallContractRule),
    }
}

fn require_sweep_rule(e: &Env, context_rule: &ContextRule) -> Address {
    let token = call_contract_token(e, context_rule);
    if !is_contract_address(&token) {
        panic_with_error!(e, SweepError::TokenNotContract);
    }
    if !context_rule.signers.is_empty() {
        panic_with_error!(e, SweepError::SignersNotAllowed);
    }
    token
}

#[contractimpl]
impl Policy for DepositSweepPolicy {
    type AccountParams = SweepInstallParams;

    fn enforce(
        e: &Env,
        context: Context,
        _authenticated_signers: Vec<Signer>,
        context_rule: ContextRule,
        smart_account: Address,
    ) {
        // No `require_auth` and no read of `authenticated_signers`. See the
        // module docs. The rule shape is checked again so a Default rule can
        // never be satisfied by this policy, even if `install` was bypassed.
        let token = call_contract_token(e, &context_rule);
        let ContractContext { contract, fn_name, args } = match context {
            Context::Contract(call) => call,
            _ => panic_with_error!(e, SweepError::NotAContractCall),
        };
        if contract != token {
            panic_with_error!(e, SweepError::WrongTarget);
        }
        if fn_name != Symbol::new(e, "transfer_from") {
            panic_with_error!(e, SweepError::WrongFunction);
        }
        if args.len() != 4 {
            panic_with_error!(e, SweepError::BadArgs);
        }
        let spender = Address::try_from_val(e, &args.get_unchecked(0))
            .unwrap_or_else(|_| panic_with_error!(e, SweepError::BadArgs));
        let from = Address::try_from_val(e, &args.get_unchecked(1))
            .unwrap_or_else(|_| panic_with_error!(e, SweepError::BadArgs));
        let to = Address::try_from_val(e, &args.get_unchecked(2))
            .unwrap_or_else(|_| panic_with_error!(e, SweepError::BadArgs));
        // The amount is not a policy concern (zero, negative and i128::MAX are
        // all authorized). It still has to be an i128 so a differently typed
        // fourth argument cannot slip through.
        if i128::try_from_val(e, &args.get_unchecked(3)).is_err() {
            panic_with_error!(e, SweepError::BadArgs);
        }
        if spender != smart_account {
            panic_with_error!(e, SweepError::SpenderNotAccount);
        }
        if !is_classic_account(&from) {
            panic_with_error!(e, SweepError::FromNotClassicAccount);
        }
        if to != smart_account {
            panic_with_error!(e, SweepError::ToNotAccount);
        }
    }

    fn install(
        e: &Env,
        _params: SweepInstallParams,
        context_rule: ContextRule,
        smart_account: Address,
    ) {
        smart_account.require_auth();
        let token = require_sweep_rule(e, &context_rule);
        SweepRuleInstalled { smart_account, context_rule_id: context_rule.id, token }.publish(e);
    }

    fn uninstall(e: &Env, context_rule: ContextRule, smart_account: Address) {
        smart_account.require_auth();
        SweepRuleUninstalled { smart_account, context_rule_id: context_rule.id }.publish(e);
    }
}

#[cfg(test)]
mod test;
