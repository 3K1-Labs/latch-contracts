//! Owner-authorized install of deposit-sweep rules.
//!
//! This is a separate contract from the sweep policy because Soroban rejects
//! re-entering a contract, and `add_context_rule` calls back into the policy's
//! `install`. The call stack here is installer → account → policy, three
//! different contracts.
//!
//! [`DepositSweepInstaller::install_rules`] is what an existing wallet calls
//! to attach sweep rules for USDC and native XLM, and what it calls again
//! later to add a token such as EURC. The arguments are the account, the
//! policy, and the tokens. A deposit G is not an argument, so the passkey
//! challenge can be prepared before that G exists. One call is one
//! authorization tree, which is one passkey prompt.
#![no_std]

use deposit_sweep_common::signerless_policy_map;
use soroban_sdk::{
    contract, contractclient, contracterror, contractimpl, panic_with_error, Address, Env, Map,
    String, Val, Vec,
};
use stellar_accounts::smart_account::{ContextRule, ContextRuleType, Signer};

/// How many tokens one `install_rules` call will attach. Bounds the
/// authorization tree of a single passkey prompt.
pub const MAX_TOKENS: u32 = 8;

const STRKEY_LEN: u32 = 56;
const STRKEY_CONTRACT: u8 = b'C';

#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum InstallerError {
    /// `tokens` is empty or longer than [`MAX_TOKENS`].
    InvalidTokenList = 4111,
    /// The same token appears twice.
    DuplicateToken = 4112,
    /// A token address is not a contract. SAC addresses are contracts.
    TokenNotContract = 4113,
}

#[contract]
pub struct DepositSweepInstaller;

#[allow(dead_code)]
#[contractclient(name = "AccountRulesClient")]
trait AccountRules {
    fn add_context_rule(
        e: &Env,
        context_type: ContextRuleType,
        name: String,
        valid_until: Option<u32>,
        signers: Vec<Signer>,
        policies: Map<Address, Val>,
    ) -> ContextRule;
}

fn is_contract_address(address: &Address) -> bool {
    let bytes = address.to_string().to_bytes();
    bytes.len() == STRKEY_LEN && bytes.get(0) == Some(STRKEY_CONTRACT)
}

#[contractimpl]
impl DepositSweepInstaller {
    /// Attaches one signerless `CallContract(token)` sweep rule per token.
    ///
    /// Returns the new rule ids, in the same order as `tokens`. Calling this
    /// again with a different token adds a rule and leaves the earlier rules
    /// in place.
    ///
    /// # Errors
    ///
    /// * [`InstallerError::InvalidTokenList`]
    /// * [`InstallerError::DuplicateToken`]
    /// * [`InstallerError::TokenNotContract`]
    /// * the policy's `install` errors, if `policy` is the sweep policy and the
    ///   account rejects the rule shape
    pub fn install_rules(
        e: &Env,
        smart_account: Address,
        policy: Address,
        tokens: Vec<Address>,
    ) -> Vec<u32> {
        if tokens.is_empty() || tokens.len() > MAX_TOKENS {
            panic_with_error!(e, InstallerError::InvalidTokenList);
        }
        for i in 0..tokens.len() {
            let token = tokens.get_unchecked(i);
            if !is_contract_address(&token) {
                panic_with_error!(e, InstallerError::TokenNotContract);
            }
            for j in 0..i {
                if token == tokens.get_unchecked(j) {
                    panic_with_error!(e, InstallerError::DuplicateToken);
                }
            }
        }

        // After the arguments are known to be well formed. The account
        // authorizes this call; `add_context_rule` and `install` authenticate
        // the same account from inside it. None of the arguments is a deposit
        // address. On testnet this was one auth entry.
        smart_account.require_auth();

        // Same `SweepInstallParams::V1` the policy decodes. No deposit address.
        let policies = signerless_policy_map(e, &policy);
        let signers: Vec<Signer> = Vec::new(e);
        let name = String::from_str(e, "sweep");
        let account = AccountRulesClient::new(e, &smart_account);
        let mut ids: Vec<u32> = Vec::new(e);
        for token in tokens.iter() {
            let rule = account.add_context_rule(
                &ContextRuleType::CallContract(token),
                &name,
                &None,
                &signers,
                &policies,
            );
            ids.push_back(rule.id);
        }
        ids
    }
}

#[cfg(test)]
mod test;
