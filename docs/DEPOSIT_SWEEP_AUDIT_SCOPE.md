# Deposit-sweep policy — audit addendum scope

Scope note for an OtterSec addendum (or a follow-up engagement) covering the
deposit-G sweep policy. This code is **not** part of audit-v1. `main` stays
frozen at the audit-v1 tag; this work is a review-only branch.

ADR-0031 is the design. The strict testnet PoC (registered `from`, owner-signed
`rotate`) is not what this crate implements.

## In scope

| Crate | Role |
|---|---|
| `policies/deposit-sweep-policy` | The policy. `enforce` / `install` / `uninstall`. No storage. |
| `policies/deposit-sweep-installer` | `install_rules`: one owner authorization attaches one signerless rule per token, and the same call later adds a token. |
| `policies/deposit-sweep-common` | Shared `SweepInstallParams::V1`. Not a contract. Not deployed. |

The interesting question is the interaction with OpenZeppelin context-rule
auth on the **pinned** `stellar-accounts` `0.7.3` account: a signerless
`CallContract(token)` rule whose only policy is this one, `remove_policy` of
that policy, and what a missing policy would authorize.

Out of scope: the frozen account, factory, verifiers, and every other policy.
Also out of scope: passkey PRF derivation, the relayer, and latch-api. Those
are client and service work.

## What the policy allows

Attached to `CallContract(<token SAC>)` with an empty signer list, `enforce`
accepts only:

`token.transfer_from(spender = this account, from = classic G, to = this account, amount)`

| Check | Error |
|---|---|
| Rule is not `CallContract` (`Default`, `CreateContract`) | 4107 |
| Called contract is not the rule's token | 4108 |
| Context is not a contract call | 4101 |
| Function is not `transfer_from` (`transfer`, `approve`, …) | 4102 |
| Not exactly four arguments, or one does not decode (`Address`, `Address`, `Address`, `i128`) | 4103 |
| `spender` is not the account | 4104 |
| `from` is not a 56-character `G` strkey (a contract address) | 4105 |
| `to` is not the account | 4106 |
| Install: token address is not a contract | 4109 |
| Install: the rule has signers | 4110 |

4100 is unused. The strict PoC used it for "no registered deposit". This
variant has no registry. Installer-only errors, for a bad token list, are
4111 (empty or more than 8), 4112 (duplicate), 4113 (not a contract).

The amount is not a policy concern. Zero, negative, and `i128::MAX` are
authorized; the token rejects what it rejects. A muxed value in an `Address`
slot fails to decode (4103). On this SDK, `Address` is only `G` or `C`, so an
`M` or `W` strkey cannot be a `transfer_from` argument.

There is no `from` registry and no `rotate`. Any classic account that has
approved the smart account can be swept into it, for as long as that
allowance lives, including older epochs. The allowance is the gate. Contract
`from` is rejected so a later C-to-C pull cannot be fired through a sweep
rule.

## Install, and why it is a second contract

`install` and `uninstall` call `smart_account.require_auth()` and check the
rule shape. They store nothing. OpenZeppelin says `uninstall` should panic
when the policy was not installed, so a cleanup is not skipped. There is
nothing to clean up, so uninstall is idempotent. The account calls it through
`try_uninstall`. The account's rule-to-policy list is what attaches the
policy. A lapsed TTL cannot brick a sweep, because `enforce` does not read
storage.

`enforce` does **not** call `require_auth`, and it ignores
`authenticated_signers`. OpenZeppelin's guideline exists so a policy that
writes storage cannot be driven by a stranger. This `enforce` writes nothing.
The account calls it from `__check_auth`. A nested `require_auth` there would
demand a signer on the rule that exists in order to have none. A direct call
to `enforce` moves no funds.

Soroban rejects re-entering a contract. `add_context_rule` calls back into
`install`, so `install_rules` cannot live on the policy. The installer is a
different contract. The stack is installer → account → policy.

`install_rules(account, policy, tokens)` is the owner-authorized flow. The
relayer submits it; the account authorizes it. The arguments are the account,
the policy address, and the token contracts. A deposit G is not an argument,
so the passkey challenge can be simulated and signed before that G exists.
The same call later, with one new token, adds a rule and leaves the others.
A direct `add_context_rule` with an empty signer list and
`SweepInstallParams::V1` is the one-token form of the same install. The signed
value is the unit variant `V1`, which cannot encode an address.

## OpenZeppelin 0.7.2 / 0.7.3 / GHSA-jpg9

The brief described the audited account as pinned to 0.7.2. **This tree is
pinned to `=0.7.3`.** `docs/AUDIT_SCOPE.md` records the bump on 2026-12-09,
before audit kickoff, specifically for
[GHSA-jpg9-m7w4-c7wc](https://github.com/OpenZeppelin/stellar-contracts/security/advisories/GHSA-jpg9-m7w4-c7wc).
0.7.2 was documentation only. The vulnerable releases are 0.7.0 and 0.7.1
(and any 0.7.2 build that still had that code). The fix is in 0.7.3 and
0.8.0.

Confirmed in the resolved `stellar-accounts` 0.7.3 sources, not from the
advisory text alone:

- `validate_no_delegated_context_contract` rejects a `Delegated` signer whose
  address is the contract of a context being authorized. That is the case
  where the host approved the signer with no signature.
- `validate_no_self_delegation` rejects `Delegated` of the account itself at
  configuration time.
- `do_check_auth` calls the runtime check before `authenticate`.

This branch does **not** bump OpenZeppelin. 0.8.0 needs soroban-sdk 28, changes
the signed digest, and renumbers errors. That is a separate migration
(`docs/AUDIT_SCOPE.md`, known risk 5).

### Signerless rules on 0.7.3

Proved against `LatchSmartAccount`, which calls `smart_account::do_check_auth`:

- `add_context_rule` with no signers and no policies panics with
  `NoSignersAndPolicies` (3004). A signerless rule cannot be created without
  a policy.
- A rule with no signers and this policy authorizes a matching
  `transfer_from` when `AuthPayload.signers` is empty and
  `context_rule_ids` selects that rule. `transfer`, `approve`, a contract
  `from`, a spender other than the account, and `to` other than the account
  are rejected with the policy's own codes.
- Selecting the admin `Default` rule (it has a signer and no policy) with an
  empty signer map fails with `UnvalidatedContext` (3002). For a rule with no
  policies, every signer must authenticate.
- `remove_policy` of the only policy on a signerless rule panics with 3004.
  The rule is unchanged and still enforces the policy. OZ's own
  `remove_policy_last_one_fails` test is the same case.
- A call whose contract does not match the rule's `CallContract` token fails
  in the account with 3002, before `enforce`. `enforce` still checks the
  target (4108) when it is invoked directly.

So a signerless rule cannot exist without a policy, and `remove_policy`
cannot leave it that way. While the policy is attached, OZ does not require
the rule's signers: signer checks are deferred to `enforce`. This policy
ignores signers on purpose. `install` therefore refuses a rule that already
has signers (4110), so attaching it cannot silently stop requiring them.
`add_signer` after install is an owner action. It does not widen what the
rule can do, because `enforce` still only allows the sweep shape, and it does
not start requiring those signers. To turn sweeps off, the owner removes the
rule. Removing the policy alone is rejected by the account.

Recommendation: ship this policy against the pinned 0.7.3 account wasm. Do
not treat a 0.7.2 binary as equivalent. Before any mainnet value, confirm the
deployed account wasm hash is the 0.7.3 audit candidate in `docs/BUILD.md`
(`a4f6c051…`), not the 2026-09-03 0.7.2 upload. If a deployment is still on
those older bytes, upgrade that account to the audited 0.7.3 wasm before
enabling sweep rules. That upgrade is an account-wasm change and is out of
scope for this PR; it should be called out to the auditor rather than folded
into this branch.

## Invariants

1. A sweep rule moves tokens only into the account that installed it, and
   only out of a classic G, and only by `transfer_from` on that rule's token.
2. The owner's passkey (the admin rule) is still required for every other
   call, including sends out of the account and changes to rules.
3. The signed install does not mention a deposit address.
4. There is no admin key on the policy or the installer.

## Testnet evidence (2026-12-15, protocol testnet, stellar-cli 30.0.1)

Run with `scripts/testnet-deposit-sweep.mjs` against a `LatchSmartAccount` built from
this repo (`stellar-accounts` 0.7.3), not the 0.8.0 PoC account. LUSD and LEUR are
issued assets standing in for USDC and EURC (same SAC interface; testnet USDC cannot
be minted here). Native XLM is the real native SAC
`CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC`.

| | |
|---|---|
| Account C | `CD7TEAX2IOIUC2UGQYQMONF2BPXBF6L4Z2MI3UYZ57D6GA7KV33Q3MM7` |
| Policy | `CCLS63FK7NSMGUDQE54I3BY5ZZFEO2HNA2NF75LK46ABDHJTK6GFC52N` |
| Installer | `CCYXZ34N52LP3O3RMRAEXBQQ36OMTTP47OE257RVPKC32BK7QGNIQCOA` |
| G epoch 0 (merged) | `GAVAIDCRGY4ILFJ635GECZVNVZ3C2RSKMPEHFUTMQ6CYLZPDJCVU3LGO` |
| G epoch 1 | `GA6LGVCE7ZZKCFNLQ27AEOWJFACZHP7NNK32UVLSFPQLT3LDDW3MJMGY` |

The install transaction was signed before either G key existed. The signed XDR
contains neither public key. It is one auth entry, three contexts, all on the
admin rule: `install_rules` plus one `add_context_rule` per token. Submitted
after G0 was sponsored: `bf1b71aee4f921ac901e3b2a7042fcaa5f5c373871db9338734bc67d01447e67`,
fee 0.1067758 XLM, rule ids 1 (LUSD) and 2 (native).

| Step | Tx | Fee (XLM) |
|---|---|---|
| Sponsor G0 + LUSD trustline | `95b42a7d9eb4c7c12a9e113da605a3c26bb8e54b628b9e07df785a77298f2979` | 0.0000400 |
| G0 `approve` LUSD, `i128::MAX`, ledger 9257087 | `3a79c48e29d97bd9c4d7d9cd81463edc52fb83623e4a9976e21135c2e5893188` | 0.1188017 |
| G0 `approve` native | `9efbd9bd08f05ccd8a582d5c0ba882d30114d8d8de1e76cb13bf0d6417053901` | 0.1187872 |
| Sweep G0 LUSD (first, creates the balance) | `ff0a409ac9a4ffe2c416a53a0ed6afba76c8616217af0139d578ecf06290ea9f` | 0.0869651 |
| Sweep G0 XLM (first) | `efbfbfc25fa9eb8f5880960100cebac34ede1295dea3d539a32cbcf8bfcddf87` | 0.0669063 |
| Sweep G0 LUSD again, same rule, no rotate | `61b6c29dbf92e8adc9edb4bf403874c677b4026161c4200f965292b847482717` | 0.0012979 |
| Add LEUR (`install_rules` on the existing account) | `4c8775dde1cb67d3af2e98af4a4bc18d4a87f0945ec849e8a80c896dced2a9ab` | 0.0121196 |
| Sweep G0 LEUR | `9968aeb709742308ec792a3c282cc69271e1de37f3f896deb8095b7409a03ce4` | 0.0670193 |
| Merge G0, sponsor G1 | `319a0bcffe19aa24aa7d66bc1787f5bc64c65da12c3e9a6c7bf59869b21923ad` | 0.0000700 |
| G1 `approve` LUSD | `e3c3de72efa664fc7a67f774ad9bb157e361ff23d418f02f60cb9fd9d33f8b40` | 0.1188011 |
| G1 `approve` native | `21d3d0a0419ae9308115b514c604115fd04d9c965dddfde9c5515711082f68cf` | 0.1187867 |
| Sweep G1 LUSD (same rule 1) | `6a81973cc873081688b913e82f7550ce977b3e8bd5a13cfe50cc5b4b8cb03c55` | 0.0012979 |
| Sweep G1 XLM (same rule 2) | `09aa79321f18e32511db8efb71294627371464a05cd8985cde9619e05e8c65db` | 0.0012755 |
| Payment to merged G0 | `a7c4e90b328739cf9a056b4b89f4c38636c7998da7206be83af3a69120609cad` | 0.0000100 |

The merged-G payment failed with `op_inner.payment = no_destination`. A
`transfer` (not `transfer_from`) selected against the LUSD sweep rule was
rejected in simulation with `HostError: Error(Auth, InvalidAction)`. The
distinct 4102 code is asserted in the unit tests; on the network that panic
is what fails the account's `__check_auth`.

Sweeps used `context_rule_ids` and an empty signer map. Nothing called
`rotate`. The second epoch was swept by the rules installed for the first.
Repeat sweeps, after the balance entry exists, cost about 0.0013 XLM, which
matches the earlier PoC. The relayer key started at 10000 XLM (friendbot) and
finished at 9998.9712220 XLM, uploads and deploys included.

## Deviations from the strict PoC

- No registered `from`, no `rotate`, no persistent deposit address. Rotation
  is off-chain: sweep, merge, sponsor the next G, approve. Old epochs stay
  sweepable until their own allowance ends.
- `from` must be a classic G. That is the hardening ADR-0031 §5.4 recommends.
- Install of several tokens is one contract call on a separate installer,
  because of the re-entry rule above. The PoC installed rules one at a time.
