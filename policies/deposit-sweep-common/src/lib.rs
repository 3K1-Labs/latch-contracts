//! Types shared by the deposit-sweep policy and its installer.
//!
//! This crate is not a contract. Keeping the install-parameter encoding here
//! means both contracts agree on it without the installer wasm linking the
//! policy's entry points.
#![no_std]

use soroban_sdk::{contracttype, Address, Env, IntoVal, Map, Val};

/// Install argument. The only valid value is [`SweepInstallParams::V1`].
///
/// A deposit address is intentionally not a field. The value the owner signs
/// does not change when the deposit G is created, rotated or thrown away.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SweepInstallParams {
    V1,
}

/// Policy map for `add_context_rule`.
///
/// The mapped value is [`SweepInstallParams::V1`]. It does not contain a
/// deposit address, so the owner's signature can be collected before the
/// deposit G exists.
pub fn signerless_policy_map(e: &Env, policy: &Address) -> Map<Address, Val> {
    let mut policies = Map::new(e);
    policies.set(policy.clone(), SweepInstallParams::V1.into_val(e));
    policies
}
