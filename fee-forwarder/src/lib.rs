//! Permissioned fee forwarder — lets `latch-relayer` sponsor gasless
//! transactions for Latch accounts that hold no XLM.
//!
//! Singleton, permissioned contract shared across every Latch account, same
//! pattern as `ed25519-verifier`/`threshold-policy` (not deployed per
//! account). Permissioned because Latch controls both sides of the flow —
//! the wallet and the relayer — so the executor role is reserved for
//! `latch-relayer`'s own operating address(es), not an open relayer market.
//!
//! This is a thin `#[contract]` wrapper around OZ's `stellar-fee-abstraction`
//! helpers (`stellar_fee_abstraction::collect_fee_and_invoke` and friends) —
//! all real fee-collection logic lives upstream, this crate only supplies the
//! deployable contract shell plus the role-gating that makes the flow
//! permissioned. Follows OZ's `examples/fee-forwarder-permissioned` reference
//! contract.
//!
//! # How it works
//!
//! - `__constructor(admin, manager, executors)` — sets `admin`, grants
//!   `manager` the `manager` role, and grants each address in `executors` the
//!   `executor` role. `AccessControl` (below) exposes `grant_role`/
//!   `revoke_role` for admin/manager-authorized follow-up changes to either
//!   role after deployment.
//! - `forward` — the sponsored-transaction entrypoint. The account signs one
//!   authorization tree covering `forward()`, with sub-invocations for
//!   `fee_token.approve(fee_forwarder, max_fee_amount, expiration_ledger)` (if
//!   needed) and the actual target call. The relayer, gated to the `executor`
//!   role by `#[only_role]`, fills in the real `fee_amount` (must be `<=
//!   max_fee_amount`) and submits, paying the network's XLM fee itself.
//!   Requires **both** the user's and the executor's authorization — collects
//!   the fee and forwards the target call atomically: if either step fails, the
//!   whole transaction (including the fee collection) reverts.
//! - `enable_fee_token` / `disable_fee_token` — manager-gated allowlist
//!   management for which tokens `forward` accepts as a fee. The allowlist is
//!   disabled (all tokens accepted) until the first token is enabled — see
//!   `stellar_fee_abstraction::is_allowed_fee_token`. Every token that is
//!   enabled, or used as `fee_token` in `forward`, is recorded permanently so
//!   disabling it later cannot reopen a sweep of leftover fees.
//! - `sweep_tokens` — manager-gated withdrawal of fees this contract has
//!   collected.
//!
//! # Security Warning
//!
//! `collect_fee_and_invoke` only authorizes the user's *input* — it does not
//! vet whether the forwarded call is safe for the user to make. Simulating
//! the outcome of `target_contract.target_fn(target_args)` before signing is
//! the invoker's (the account's own signer's) responsibility, same as any
//! other authorization the account signs.
//!
//! `forward` itself refuses to target this contract, refuses SEP-41 calls
//! that would debit, approve, or burn this contract's own balance, and
//! refuses any non-allowlisted function on a protected fee token. After the
//! target call it also checks that this contract's fee-token balance did not
//! fall, so a nested drain still reverts the transaction.
#![no_std]

use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, panic_with_error, symbol_short,
    token::TokenClient, Address, Env, Symbol, TryFromVal, Val, Vec,
};
use stellar_access::access_control::{grant_role_no_auth, set_admin, AccessControl};
use stellar_fee_abstraction::{
    collect_fee_and_invoke, is_allowed_fee_token, is_fee_token_allowlist_enabled,
    set_allowed_fee_token, sweep_token, FeeAbstractionApproval,
};
use stellar_macros::only_role;

const MANAGER_ROLE: Symbol = symbol_short!("manager");
const EXECUTOR_ROLE: Symbol = symbol_short!("executor");

const DAY_IN_LEDGERS: u32 = 17280;
const FEE_FORWARDER_EXTEND_AMOUNT: u32 = 30 * DAY_IN_LEDGERS;
const FEE_FORWARDER_TTL_THRESHOLD: u32 = FEE_FORWARDER_EXTEND_AMOUNT - DAY_IN_LEDGERS;

/// Persistent record of every token this forwarder has treated as a fee
/// token. Kept after `disable_fee_token` so leftover balances stay protected.
#[contracttype]
pub enum FeeForwarderStorageKey {
    EverEnabledFeeToken(Address),
}

/// Error codes for `FeeForwarder`'s own checks, distinct from
/// `FeeAbstractionError` (5000+) and `AccessControlError` (2000+). Numbered
/// starting at `1`.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum FeeForwarderError {
    /// `forward` targeted this contract itself.
    TargetIsForwarder = 1,
    /// The forwarded call would debit, approve, or burn this contract's
    /// tokens, or invoked a non-allowlisted function on a protected fee token.
    UnsafeFeeTokenCall = 2,
    /// A SEP-41 debit/approve argument was missing or was not an `Address`.
    InvalidTargetArgs = 3,
    /// The target call reduced this contract's balance of a protected token.
    ForwarderBalanceDecreased = 4,
}

#[contract]
pub struct FeeForwarder;

#[contractimpl]
impl FeeForwarder {
    /// Sets `admin`, grants `manager` the `manager` role, and grants each
    /// address in `executors` the `executor` role.
    pub fn __constructor(env: Env, admin: Address, manager: Address, executors: Vec<Address>) {
        set_admin(&env, &admin);
        grant_role_no_auth(&env, &manager, &MANAGER_ROLE, &admin);

        for executor in executors.iter() {
            grant_role_no_auth(&env, &executor, &EXECUTOR_ROLE, &admin);
        }
    }

    /// Collects `fee_amount` of `fee_token` from `user` and forwards the
    /// call to `target_contract.target_fn(target_args)`, atomically.
    ///
    /// Requires authorization from both `user` (covering `fee_token`,
    /// `max_fee_amount`, `expiration_ledger`, and the target call — not
    /// `fee_amount` or `relayer`, which are only known once the executor
    /// picks up the request) and `relayer` (who must hold the `executor`
    /// role).
    ///
    /// The forwarded call cannot target this contract, cannot debit or
    /// approve this contract's tokens, and cannot invoke arbitrary functions
    /// on a fee token this contract has ever collected or enabled.
    ///
    /// # Errors
    ///
    /// * [`FeeForwarderError::TargetIsForwarder`] - If `target_contract` is
    ///   this contract.
    /// * [`FeeForwarderError::UnsafeFeeTokenCall`] - If the target call would
    ///   move, approve, or burn this contract's tokens, or is not a safe SEP-41
    ///   function on a protected fee token.
    /// * [`FeeForwarderError::InvalidTargetArgs`] - If a SEP-41 debit or
    ///   approve argument is missing or is not an address.
    /// * [`FeeForwarderError::ForwarderBalanceDecreased`] - If the target call
    ///   reduced this contract's balance of `fee_token` or of another protected
    ///   fee token it targeted.
    /// * [`stellar_fee_abstraction::FeeAbstractionError::FeeTokenNotAllowed`]
    ///   - If `fee_token` is not on the allowlist (once the allowlist is
    ///     enabled).
    /// * [`stellar_fee_abstraction::FeeAbstractionError::InvalidFeeBounds`] -
    ///   If `fee_amount` is `<= 0` or exceeds `max_fee_amount`.
    /// * [`stellar_access::access_control::AccessControlError::Unauthorized`]
    ///   - If `relayer` does not hold the `executor` role.
    // 10 args is inherent to this entrypoint's shape: it mirrors OZ's audited
    // `collect_fee_and_invoke` parameter list plus `relayer` for
    // `#[only_role]`'s role check. Splitting into a struct would diverge from
    // the audited reference and from the ABI the companion latch-relayer
    // issue builds its off-chain signing/submission against.
    #[allow(clippy::too_many_arguments)]
    #[only_role(relayer, "executor")]
    pub fn forward(
        e: &Env,
        fee_token: Address,
        fee_amount: i128,
        max_fee_amount: i128,
        expiration_ledger: u32,
        target_contract: Address,
        target_fn: Symbol,
        target_args: Vec<Val>,
        user: Address,
        relayer: Address,
    ) -> Val {
        let forwarder = e.current_contract_address();
        if target_contract == forwarder {
            panic_with_error!(e, FeeForwarderError::TargetIsForwarder);
        }

        remember_fee_token(e, &fee_token);
        guard_forward_target(e, &forwarder, &fee_token, &target_contract, &target_fn, &target_args);

        let fee_balance_before = token_balance(e, &fee_token, &forwarder);
        let other_protected_before = if target_contract != fee_token
            && is_protected_fee_token(e, &target_contract, &fee_token)
        {
            Some(token_balance(e, &target_contract, &forwarder))
        } else {
            None
        };

        let result = collect_fee_and_invoke(
            e,
            &fee_token,
            fee_amount,
            max_fee_amount,
            expiration_ledger,
            &target_contract,
            &target_fn,
            &target_args,
            &user,
            &forwarder,
            FeeAbstractionApproval::Lazy,
        );

        let fee_balance_after = token_balance(e, &fee_token, &forwarder);
        let min_fee_balance = fee_balance_before
            .checked_add(fee_amount)
            .unwrap_or_else(|| panic_with_error!(e, FeeForwarderError::ForwarderBalanceDecreased));
        if fee_balance_after < min_fee_balance {
            panic_with_error!(e, FeeForwarderError::ForwarderBalanceDecreased);
        }

        if let Some(before) = other_protected_before {
            if token_balance(e, &target_contract, &forwarder) < before {
                panic_with_error!(e, FeeForwarderError::ForwarderBalanceDecreased);
            }
        }

        result
    }

    /// Adds `token` to the fee-token allowlist. Manager-gated.
    ///
    /// Also records `token` as ever-enabled so a later `disable_fee_token`
    /// cannot reopen a `forward` sweep of leftover fees.
    #[only_role(operator, "manager")]
    pub fn enable_fee_token(e: &Env, token: Address, operator: Address) {
        set_allowed_fee_token(e, &token, true);
        remember_fee_token(e, &token);
    }

    /// Removes `token` from the fee-token allowlist. Manager-gated.
    ///
    /// The ever-enabled record is kept: `forward` still refuses to debit
    /// this contract's balance of `token`.
    #[only_role(operator, "manager")]
    pub fn disable_fee_token(e: &Env, token: Address, operator: Address) {
        set_allowed_fee_token(e, &token, false);
    }

    /// Transfers this contract's entire balance of `token` to `recipient`.
    /// Manager-gated. Returns the amount swept.
    #[only_role(operator, "manager")]
    pub fn sweep_tokens(e: &Env, token: Address, recipient: Address, operator: Address) -> i128 {
        sweep_token(e, &token, &recipient)
    }
}

#[contractimpl(contracttrait)]
impl AccessControl for FeeForwarder {}

fn remember_fee_token(e: &Env, token: &Address) {
    let key = FeeForwarderStorageKey::EverEnabledFeeToken(token.clone());
    e.storage().persistent().set(&key, &true);
    e.storage().persistent().extend_ttl(
        &key,
        FEE_FORWARDER_TTL_THRESHOLD,
        FEE_FORWARDER_EXTEND_AMOUNT,
    );
}

fn is_protected_fee_token(e: &Env, token: &Address, current_fee_token: &Address) -> bool {
    if token == current_fee_token {
        return true;
    }
    let key = FeeForwarderStorageKey::EverEnabledFeeToken(token.clone());
    if e.storage().persistent().has(&key) {
        e.storage().persistent().extend_ttl(
            &key,
            FEE_FORWARDER_TTL_THRESHOLD,
            FEE_FORWARDER_EXTEND_AMOUNT,
        );
        return true;
    }
    // Currently allowlisted tokens stay protected even if this wasm was
    // upgraded after they were enabled and before the ever-enabled record
    // existed. When the allowlist is off, `is_allowed_fee_token` is true for
    // every address, so that check is gated on the allowlist being enabled.
    is_fee_token_allowlist_enabled(e) && is_allowed_fee_token(e, token)
}

fn token_balance(e: &Env, token: &Address, holder: &Address) -> i128 {
    TokenClient::new(e, token).balance(holder)
}

fn guard_forward_target(
    e: &Env,
    forwarder: &Address,
    fee_token: &Address,
    target_contract: &Address,
    target_fn: &Symbol,
    target_args: &Vec<Val>,
) {
    let transfer = Symbol::new(e, "transfer");
    let transfer_from = Symbol::new(e, "transfer_from");
    let burn = Symbol::new(e, "burn");
    let burn_from = Symbol::new(e, "burn_from");
    let approve = Symbol::new(e, "approve");

    if target_fn == &transfer || target_fn == &burn {
        reject_if_forwarder_is_debited(e, target_args, 0, forwarder);
    } else if target_fn == &transfer_from || target_fn == &burn_from {
        reject_if_forwarder_is_debited(e, target_args, 1, forwarder);
    } else if target_fn == &approve {
        reject_if_forwarder_is_debited(e, target_args, 0, forwarder);
    } else if is_protected_fee_token(e, target_contract, fee_token) {
        panic_with_error!(e, FeeForwarderError::UnsafeFeeTokenCall);
    }
}

fn reject_if_forwarder_is_debited(e: &Env, args: &Vec<Val>, index: u32, forwarder: &Address) {
    let val = args
        .get(index)
        .unwrap_or_else(|| panic_with_error!(e, FeeForwarderError::InvalidTargetArgs));
    let addr = Address::try_from_val(e, &val)
        .unwrap_or_else(|_| panic_with_error!(e, FeeForwarderError::InvalidTargetArgs));
    if addr == *forwarder {
        panic_with_error!(e, FeeForwarderError::UnsafeFeeTokenCall);
    }
}

#[cfg(test)]
mod test;
