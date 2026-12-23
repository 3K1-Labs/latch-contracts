#!/usr/bin/env bash
# Deploy the deposit-sweep policy and its installer.
#
# Test networks only. The contracts are outside audit-v1; see
# docs/DEPOSIT_SWEEP_AUDIT_SCOPE.md. This script refuses mainnet.
#
# Usage:
#   SOURCE=my-testnet-key NETWORK=testnet scripts/deploy-deposit-sweep.sh
#
# SOURCE is a stellar-cli identity that can pay the deploy fees.
# NETWORK defaults to testnet and must already be configured in stellar-cli.
set -euo pipefail

NETWORK="${NETWORK:-testnet}"
case "${NETWORK}" in
  mainnet | public | pubnet)
    echo "refusing to deploy to ${NETWORK}: the sweep policy is not audited for mainnet" >&2
    exit 1
    ;;
esac
if [[ -z "${SOURCE:-}" ]]; then
  echo "set SOURCE to a stellar-cli identity that will pay the deploy fees" >&2
  exit 1
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "${root}"

stellar contract build --package deposit-sweep-policy
stellar contract build --package deposit-sweep-installer

policy_wasm="target/wasm32v1-none/release/deposit_sweep_policy.wasm"
installer_wasm="target/wasm32v1-none/release/deposit_sweep_installer.wasm"

echo "policy wasm sha256:    $(shasum -a 256 "${policy_wasm}")"
echo "installer wasm sha256: $(shasum -a 256 "${installer_wasm}")"

echo "policy contract:"
stellar contract deploy \
  --wasm "${policy_wasm}" \
  --source "${SOURCE}" \
  --network "${NETWORK}"

echo "installer contract:"
stellar contract deploy \
  --wasm "${installer_wasm}" \
  --source "${SOURCE}" \
  --network "${NETWORK}"
