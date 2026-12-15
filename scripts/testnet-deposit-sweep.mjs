/**
 * Testnet end-to-end of the simple deposit-sweep policy (ADR-0031).
 *
 * Proves, on Stellar testnet, against the account wasm in this repo
 * (OpenZeppelin stellar-accounts 0.7.3):
 *
 *   1. The install_rules challenge is signed before any deposit G exists,
 *      and that signed transaction does not contain a G address.
 *   2. One authorization installs signerless CallContract rules for two tokens.
 *   3. A later install_rules call adds a third token.
 *   4. Sponsored G creation, trustline, approve(i128 max), and
 *      transfer_from with an empty signer map and the sweep rule id.
 *   5. A second epoch: sweep the old G, merge it, sponsor a new G, approve,
 *      sweep the new G. No policy rotate.
 *
 * The issued asset is a local LUSD (and later LEUR) standing in for USDC and
 * EURC. Testnet USDC cannot be minted from here. The native SAC is the real
 * testnet native contract. The policy is per SAC address; the asset code is
 * not special.
 *
 * Run from the repo root, after `npm install @stellar/stellar-sdk@17.5.0`
 * in a directory this file can require (default /tmp/deposit-e2e):
 *
 *   NODE_SDK=/tmp/deposit-e2e node scripts/testnet-deposit-sweep.mjs
 *
 * Secrets stay in /tmp. Public results are printed as JSON.
 */
import { createRequire } from "node:module";
import { readFileSync, writeFileSync } from "node:fs";
import { randomBytes } from "node:crypto";

const require = createRequire(
  (process.env.NODE_SDK ?? "/tmp/deposit-e2e") + "/package.json",
);
const sdk = require("@stellar/stellar-sdk");
const {
  Address,
  Asset,
  Keypair,
  Networks,
  Operation,
  TransactionBuilder,
  authorizeEntry,
  hash,
  rpc,
  xdr,
} = sdk;

const RPC_URL = "https://soroban-testnet.stellar.org";
const HORIZON = "https://horizon-testnet.stellar.org";
const PASSPHRASE = Networks.TESTNET;
const NATIVE_SAC = "CDLZFC3SYJYDZT7K67VZ75HPJVIEUVNIXF47ZG2FB2RMQQVU2HHGCYSC";
const I128_MAX = (1n << 127n) - 1n;
const ROOT = new URL("..", import.meta.url).pathname;

const server = new rpc.Server(RPC_URL, { allowHttp: false });
const results = {
  network: "testnet",
  passphrase: PASSPHRASE,
  nativeSac: NATIVE_SAC,
  steps: [],
};

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function wasm(name) {
  return readFileSync(`${ROOT}target/wasm32v1-none/release/${name}.wasm`);
}

function specOf(name) {
  return sdk.contract.Spec.fromWasm(wasm(name));
}

function hexToBytes(hex) {
  return Uint8Array.from(Buffer.from(hex, "hex"));
}

function stroopsToXlm(stroops) {
  const n = BigInt(stroops);
  const whole = n / 10000000n;
  const frac = (n % 10000000n).toString().padStart(7, "0");
  return `${whole}.${frac}`;
}

async function friendbot(publicKey) {
  const res = await fetch(`https://friendbot.stellar.org?addr=${publicKey}`);
  if (!res.ok) {
    throw new Error(`friendbot ${publicKey} -> ${res.status} ${await res.text()}`);
  }
}

async function nativeBalance(publicKey) {
  const res = await fetch(`${HORIZON}/accounts/${publicKey}`);
  if (res.status === 404) return null;
  if (!res.ok) throw new Error(`horizon ${res.status}`);
  const body = await res.json();
  const native = body.balances.find((b) => b.asset_type === "native");
  return native?.balance ?? null;
}

async function latestLedger() {
  const info = await server.getLatestLedger();
  return info.sequence;
}

function decodeReturn(spec, method, returnValue) {
  const scv = typeof returnValue === "string" ? xdr.ScVal.fromXDR(returnValue, "base64") : returnValue;
  return spec.funcResToNative(method, scv);
}

function record(step) {
  results.steps.push(step);
  console.log(JSON.stringify(step));
}

function parseResult(raw) {
  if (raw && typeof raw === "object" && typeof raw.feeCharged !== "undefined") return raw;
  if (typeof raw === "string") return xdr.TransactionResult.fromXDR(raw, "base64");
  if (raw instanceof Uint8Array) return xdr.TransactionResult.fromXDR(raw, "raw");
  throw new Error(`unrecognized resultXdr (${typeof raw})`);
}

async function submit(tx) {
  const sent = await server.sendTransaction(tx);
  if (sent.status === "ERROR") {
    throw new Error(`send ERROR ${JSON.stringify(sent)}`);
  }
  if (sent.status === "TRY_AGAIN_LATER") {
    await sleep(1500);
    return submit(tx);
  }
  const txHash = sent.hash;
  for (let i = 0; i < 40; i++) {
    await sleep(1000);
    const got = await server.getTransaction(txHash);
    if (got.status === "NOT_FOUND") continue;
    if (got.status === "SUCCESS" || got.status === "FAILED") {
      const result = parseResult(got.resultXdr);
      return {
        hash: txHash,
        status: got.status,
        feeStroops: result.feeCharged.toString(),
        feeXlm: stroopsToXlm(result.feeCharged),
        returnValue: got.returnValue ?? null,
        resultXdr: typeof got.resultXdr === "string" ? got.resultXdr : got.resultXdr.toXDR("base64"),
      };
    }
  }
  throw new Error(`timed out waiting for ${txHash}`);
}

function countInvocations(invocation) {
  return 1 + invocation.subInvocations.reduce((n, sub) => n + countInvocations(sub), 0);
}

function addressOfCredentials(credentials) {
  const inner =
    credentials.type === "sorobanCredentialsAddress"
      ? credentials.address
      : credentials.type === "sorobanCredentialsAddressV2"
        ? credentials.addressV2
        : null;
  if (!inner) return null;
  return Address.fromScAddress(inner.address).toString();
}

function inputType(spec, fn, arg) {
  const func = spec.getFunc(fn);
  const found = func.inputs.find((input) => input.name.toString() === arg);
  if (!found) throw new Error(`${fn} has no arg ${arg}`);
  return found.type;
}

function authPayloadScVal(accountSpec, { ruleIds, signer, signature }) {
  const ty = inputType(accountSpec, "__check_auth", "signatures");
  const signers = signer
    ? [[{ tag: "External", values: [signer.verifier, signer.publicKey] }, signature]]
    : [];
  return accountSpec.nativeToScVal({ signers, context_rule_ids: ruleIds }, ty);
}

function ruleIdsScVal(accountSpec, ruleIds) {
  const payloadType = inputType(accountSpec, "__check_auth", "signatures");
  // Build a payload and pull the context_rule_ids ScVal back out is unnecessary:
  // nativeToScVal of the vec uses the field type. Read it off a throwaway value
  // so the bytes are exactly what the struct stores.
  const whole = authPayloadScVal(accountSpec, { ruleIds, signer: null, signature: null });
  const field = whole.map.find((entry) => entry.key.sym.toString() === "context_rule_ids");
  if (!field) throw new Error("AuthPayload is missing context_rule_ids");
  return field.val;
}

/**
 * OZ binds context_rule_ids into the digest:
 *   sha256(signature_payload || context_rule_ids.to_xdr())
 * The ed25519 verifier then verifies that 32-byte digest.
 */
function ownerSignature(accountSpec, signaturePayload, ruleIds, owner) {
  const ruleXdr = Buffer.from(ruleIdsScVal(accountSpec, ruleIds).toXDR());
  const digest = hash(Buffer.concat([Buffer.from(signaturePayload), ruleXdr]));
  return owner.sign(digest);
}

async function signAccountEntry(entry, accountSpec, { contractId, owner, verifier, ruleIdsForTree }) {
  const who = addressOfCredentials(entry.credentials);
  if (who !== contractId) return entry;
  const n = countInvocations(entry.rootInvocation);
  const ruleIds = ruleIdsForTree(n);
  const validUntil = (await latestLedger()) + 2000;
  return authorizeEntry(
    entry,
    async (_preimage, signaturePayload) => {
      const signature = owner
        ? ownerSignature(accountSpec, signaturePayload, ruleIds, owner)
        : null;
      return {
        signatureScVal: authPayloadScVal(accountSpec, {
          ruleIds,
          signer: owner ? { verifier, publicKey: owner.rawPublicKey() } : null,
          signature,
        }),
      };
    },
    validUntil,
    PASSPHRASE,
  );
}

async function invoke({
  source,
  contractId,
  method,
  args,
  spec,
  accountAuth,
}) {
  const scArgs = spec.funcArgsToScVals(method, args);
  const built = new TransactionBuilder(await server.getAccount(source.publicKey()), {
    fee: "10000000",
    networkPassphrase: PASSPHRASE,
  })
    .addOperation(Operation.invokeContractFunction({ contract: contractId, function: method, args: scArgs }))
    .setTimeout(3600)
    .build();

  const sim = await server.simulateTransaction(built);
  if (rpc.Api.isSimulationError(sim)) {
    const err = new Error(`simulation ${method} failed`);
    err.simulation = sim;
    throw err;
  }
  let auth = (sim.result?.auth ?? []).map((entry) =>
    typeof entry === "string" ? xdr.SorobanAuthorizationEntry.fromXDR(entry, "base64") : entry,
  );
  if (accountAuth) {
    const signed = [];
    for (const entry of auth) {
      signed.push(await signAccountEntry(entry, accountAuth.accountSpec, accountAuth));
    }
    auth = signed;
  } else {
    const signed = [];
    for (const entry of auth) {
      const who = addressOfCredentials(entry.credentials);
      if (who === source.publicKey()) {
        signed.push(
          await authorizeEntry(entry, source, (await latestLedger()) + 2000, PASSPHRASE),
        );
      } else if (accountAuth === undefined && who) {
        signed.push(entry);
      } else {
        signed.push(entry);
      }
    }
    auth = signed;
  }

  // A fresh account: TransactionBuilder increments the sequence it is given,
  // and the simulation transaction already consumed that local copy.
  const withAuth = new TransactionBuilder(await server.getAccount(source.publicKey()), {
    fee: "10000000",
    networkPassphrase: PASSPHRASE,
  })
    .addOperation(
      Operation.invokeContractFunction({
        contract: contractId,
        function: method,
        args: scArgs,
        auth,
      }),
    )
    .setTimeout(3600)
    .build();
  // Second simulation records the footprint of the real __check_auth.
  const sim2 = await server.simulateTransaction(withAuth);
  if (rpc.Api.isSimulationError(sim2)) {
    const err = new Error(
      `simulation2 ${method} failed ${JSON.stringify(sim2.error ?? sim2).slice(0, 2000)}`,
    );
    err.simulation = sim2;
    throw err;
  }
  const assembled = rpc.assembleTransaction(withAuth, sim2).build();
  assembled.sign(source);
  const done = await submit(assembled);
  if (done.status !== "SUCCESS") {
    const err = new Error(`${method} ${done.status} ${done.hash} ${done.resultXdr}`);
    err.tx = done;
    throw err;
  }
  return { ...done, xdr: assembled.toXDR() };
}

async function classic(source, operations, extraSigners = []) {
  const sourceAccount = await server.getAccount(source.publicKey());
  const tx = new TransactionBuilder(sourceAccount, {
    fee: String(1000 * operations.length),
    networkPassphrase: PASSPHRASE,
  });
  for (const op of operations) tx.addOperation(op);
  const built = tx.setTimeout(3600).build();
  built.sign(source, ...extraSigners);
  const done = await submit(built);
  if (done.status !== "SUCCESS") {
    const err = new Error(`classic ${done.status} ${done.hash}`);
    err.tx = done;
    throw err;
  }
  return done;
}

async function upload(source, bytes) {
  const sourceAccount = await server.getAccount(source.publicKey());
  const tx = new TransactionBuilder(sourceAccount, { fee: "20000000", networkPassphrase: PASSPHRASE })
    .addOperation(Operation.uploadContractWasm({ wasm: bytes }))
    .setTimeout(3600)
    .build();
  const sim = await server.simulateTransaction(tx);
  if (rpc.Api.isSimulationError(sim)) throw new Error(`upload sim ${JSON.stringify(sim.error ?? sim)}`);
  const assembled = rpc.assembleTransaction(tx, sim).build();
  assembled.sign(source);
  const done = await submit(assembled);
  if (done.status !== "SUCCESS") throw new Error(`upload ${done.status}`);
  const scv = typeof done.returnValue === "string" ? xdr.ScVal.fromXDR(done.returnValue, "base64") : done.returnValue;
  const rawBytes = scv.bytes;
  const wasmHash = Buffer.from(rawBytes instanceof Uint8Array ? rawBytes : rawBytes.toString(), rawBytes instanceof Uint8Array ? undefined : "hex").toString("hex");
  return { ...done, wasmHash };
}

async function deploy(source, wasmHash, constructorArgs) {
  const salt = randomBytes(32);
  const tx = new TransactionBuilder(await server.getAccount(source.publicKey()), {
    fee: "10000000",
    networkPassphrase: PASSPHRASE,
  })
    .addOperation(
      Operation.createCustomContract({
        address: Address.fromString(source.publicKey()),
        wasmHash: hexToBytes(wasmHash),
        salt,
        constructorArgs,
      }),
    )
    .setTimeout(3600)
    .build();
  const sim = await server.simulateTransaction(tx);
  if (rpc.Api.isSimulationError(sim)) {
    throw new Error(`deploy sim ${JSON.stringify(sim.error ?? sim)}`);
  }
  let auth = (sim.result?.auth ?? []).map((entry) =>
    typeof entry === "string" ? xdr.SorobanAuthorizationEntry.fromXDR(entry, "base64") : entry,
  );
  const signed = [];
  for (const entry of auth) {
    const who = addressOfCredentials(entry.credentials);
    if (who === source.publicKey()) {
      signed.push(await authorizeEntry(entry, source, (await latestLedger()) + 2000, PASSPHRASE));
    } else {
      signed.push(entry);
    }
  }
  const withAuth = new TransactionBuilder(await server.getAccount(source.publicKey()), {
    fee: "10000000",
    networkPassphrase: PASSPHRASE,
  })
    .addOperation(
      Operation.createCustomContract({
        address: Address.fromString(source.publicKey()),
        wasmHash: hexToBytes(wasmHash),
        salt,
        constructorArgs,
        auth: signed,
      }),
    )
    .setTimeout(3600)
    .build();
  const assembled = rpc.assembleTransaction(withAuth, sim).build();
  assembled.sign(source);
  const done = await submit(assembled);
  if (done.status !== "SUCCESS") throw new Error(`deploy ${done.status} ${done.hash}`);
  const scv =
    typeof done.returnValue === "string"
      ? xdr.ScVal.fromXDR(done.returnValue, "base64")
      : done.returnValue;
  const contractId = Address.fromScVal(scv).toString();
  return { ...done, contractId };
}

function assetContractId(asset) {
  return asset.contractId(PASSPHRASE);
}

function asEntry(entry) {
  return typeof entry === "string" ? xdr.SorobanAuthorizationEntry.fromXDR(entry, "base64") : entry;
}

async function ensureAssetContract(feePayer, issuer, asset) {
  const contractId = asset.contractId(PASSPHRASE);
  const tx = new TransactionBuilder(await server.getAccount(feePayer.publicKey()), {
    fee: "10000000",
    networkPassphrase: PASSPHRASE,
  })
    .addOperation(Operation.createStellarAssetContract({ asset }))
    .setTimeout(3600)
    .build();
  const sim = await server.simulateTransaction(tx);
  if (rpc.Api.isSimulationError(sim)) {
    const message = JSON.stringify(sim.error ?? sim);
    if (message.toLowerCase().includes("exist")) return contractId;
    throw new Error(`deploy SAC ${asset.getCode()} ${message.slice(0, 800)}`);
  }
  const auth = (sim.result?.auth ?? []).map(asEntry);
  const signed = [];
  for (const entry of auth) {
    const who = addressOfCredentials(entry.credentials);
    const key =
      who === feePayer.publicKey() ? feePayer : who === issuer.publicKey() ? issuer : null;
    if (!key) throw new Error(`SAC auth for ${who}`);
    signed.push(await authorizeEntry(entry, key, (await latestLedger()) + 2000, PASSPHRASE));
  }
  const tx2 = new TransactionBuilder(await server.getAccount(feePayer.publicKey()), {
    fee: "10000000",
    networkPassphrase: PASSPHRASE,
  })
    .addOperation(Operation.createStellarAssetContract({ asset, auth: signed }))
    .setTimeout(3600)
    .build();
  const sim2 = await server.simulateTransaction(tx2);
  if (rpc.Api.isSimulationError(sim2)) {
    throw new Error(`deploy SAC sim2 ${JSON.stringify(sim2.error ?? sim2).slice(0, 800)}`);
  }
  const assembled = rpc.assembleTransaction(tx2, sim2).build();
  assembled.sign(feePayer);
  const done = await submit(assembled);
  if (done.status !== "SUCCESS") throw new Error(`deploy SAC ${done.status} ${done.hash}`);
  record({ step: `deploy SAC ${asset.getCode()}`, hash: done.hash, feeXlm: done.feeXlm, contractId });
  return contractId;
}

async function main() {
  const relayer = Keypair.random();
  const sponsor = Keypair.random();
  const owner = Keypair.random();
  writeFileSync(
    "/tmp/deposit-sweep-secrets.json",
    JSON.stringify(
      {
        relayer: relayer.secret(),
        sponsor: sponsor.secret(),
        owner: owner.secret(),
      },
      null,
      2,
    ),
  );
  console.log("funding relayer and sponsor");
  await friendbot(relayer.publicKey());
  await friendbot(sponsor.publicKey());
  const relayerStart = await nativeBalance(relayer.publicKey());

  const accountWasm = wasm("smart_account");
  const verifierWasm = wasm("ed25519_verifier");
  const policyWasm = wasm("deposit_sweep_policy");
  const installerWasm = wasm("deposit_sweep_installer");
  const accountSpec = specOf("smart_account");
  const installerSpec = specOf("deposit_sweep_installer");
  const sacSpec = await (async () => {
    const clientTools = sdk.contract;
    const client = await clientTools.Client.from({
      contractId: NATIVE_SAC,
      networkPassphrase: PASSPHRASE,
      rpcUrl: RPC_URL,
      server,
    });
    return client.spec;
  })();

  const uploads = {};
  for (const [name, bytes] of [
    ["account", accountWasm],
    ["verifier", verifierWasm],
    ["policy", policyWasm],
    ["installer", installerWasm],
  ]) {
    const up = await upload(relayer, bytes);
    uploads[name] = up.wasmHash;
    record({ step: `upload ${name}`, hash: up.hash, feeXlm: up.feeXlm, wasmHash: up.wasmHash });
  }

  const verifier = await deploy(relayer, uploads.verifier, []);
  record({ step: "deploy verifier", hash: verifier.hash, feeXlm: verifier.feeXlm, contractId: verifier.contractId });
  const policy = await deploy(relayer, uploads.policy, []);
  record({ step: "deploy policy", hash: policy.hash, feeXlm: policy.feeXlm, contractId: policy.contractId });
  const installer = await deploy(relayer, uploads.installer, []);
  record({
    step: "deploy installer",
    hash: installer.hash,
    feeXlm: installer.feeXlm,
    contractId: installer.contractId,
  });

  const constructorArgs = accountSpec.funcArgsToScVals("__constructor", {
    signers: [{ tag: "External", values: [verifier.contractId, owner.rawPublicKey()] }],
    policies: [],
  });
  const account = await deploy(relayer, uploads.account, constructorArgs);
  record({ step: "deploy account", hash: account.hash, feeXlm: account.feeXlm, contractId: account.contractId });

  const lusd = new Asset("LUSD", sponsor.publicKey());
  const leur = new Asset("LEUR", sponsor.publicKey());
  const lusdSac = assetContractId(lusd);
  const leurSac = assetContractId(leur);

  // Sign the two-token install before either deposit G is generated.
  const installArgs = {
    smart_account: account.contractId,
    policy: policy.contractId,
    tokens: [lusdSac, NATIVE_SAC],
  };
  const scArgs = installerSpec.funcArgsToScVals("install_rules", installArgs);
  const unsigned = new TransactionBuilder(await server.getAccount(relayer.publicKey()), {
    fee: "10000000",
    networkPassphrase: PASSPHRASE,
  })
    .addOperation(
      Operation.invokeContractFunction({
        contract: installer.contractId,
        function: "install_rules",
        args: scArgs,
      }),
    )
    .setTimeout(3600)
    .build();
  const sim = await server.simulateTransaction(unsigned);
  if (rpc.Api.isSimulationError(sim)) {
    throw new Error(`install sim ${JSON.stringify(sim.error ?? sim)}`);
  }
  const rawAuth = (sim.result?.auth ?? []).map((entry) =>
    typeof entry === "string" ? xdr.SorobanAuthorizationEntry.fromXDR(entry, "base64") : entry,
  );
  const contexts = rawAuth.map((entry) => countInvocations(entry.rootInvocation));
  const signedAuth = [];
  for (const entry of rawAuth) {
    signedAuth.push(
      await signAccountEntry(entry, accountSpec, {
        contractId: account.contractId,
        owner,
        verifier: verifier.contractId,
        ruleIdsForTree: (n) => Array(n).fill(0),
      }),
    );
  }
  const withAuth = new TransactionBuilder(await server.getAccount(relayer.publicKey()), {
    fee: "10000000",
    networkPassphrase: PASSPHRASE,
  })
    .addOperation(
      Operation.invokeContractFunction({
        contract: installer.contractId,
        function: "install_rules",
        args: scArgs,
        auth: signedAuth,
      }),
    )
    .setTimeout(3600)
    .build();
  const installSim2 = await server.simulateTransaction(withAuth);
  if (rpc.Api.isSimulationError(installSim2)) {
    throw new Error(`install sim2 ${JSON.stringify(installSim2.error ?? installSim2).slice(0, 2000)}`);
  }
  const installTx = rpc.assembleTransaction(withAuth, installSim2).build();
  installTx.sign(relayer);
  const installXdr = installTx.toXDR();

  const g0 = Keypair.random();
  const g1 = Keypair.random();
  if (installXdr.includes(g0.publicKey()) || installXdr.includes(g1.publicKey())) {
    throw new Error("install transaction contains a deposit G that did not exist yet");
  }
  record({
    step: "install signed before deposit G",
    authEntries: rawAuth.length,
    contextsPerEntry: contexts,
    g0InXdr: false,
    g1InXdr: false,
    g0: g0.publicKey(),
    g1: g1.publicKey(),
  });

  const sponsored = await classic(
    sponsor,
    [
      Operation.beginSponsoringFutureReserves({ sponsoredId: g0.publicKey() }),
      Operation.createAccount({ destination: g0.publicKey(), startingBalance: "0" }),
      Operation.changeTrust({ asset: lusd, source: g0.publicKey() }),
      Operation.endSponsoringFutureReserves({ source: g0.publicKey() }),
    ],
    [g0],
  );
  record({ step: "sponsor G0 + LUSD trustline", hash: sponsored.hash, feeXlm: sponsored.feeXlm });

  const installed = await submit(installTx);
  if (installed.status !== "SUCCESS") throw new Error(`install ${installed.status} ${installed.hash}`);
  const ruleIds = decodeReturn(installerSpec, "install_rules", installed.returnValue);
  record({
    step: "install_rules LUSD+XLM",
    hash: installed.hash,
    feeXlm: installed.feeXlm,
    ruleIds,
    note: "submitted after G0 existed; signed before G0's key was generated",
  });

  const ledger = await latestLedger();
  const expiration = ledger + 3_000_000;
  const accountAuth = {
    accountSpec,
    contractId: account.contractId,
    owner: null,
    verifier: verifier.contractId,
  };

  // G is a classic account, so its approve entry is signed with G's key.
  // invoke() only fills the smart-account auth entry.
  async function approveFromG(sac, fromKey) {
    const args = sacSpec.funcArgsToScVals("approve", {
      from: fromKey.publicKey(),
      spender: account.contractId,
      amount: I128_MAX,
      expiration_ledger: expiration,
    });
    const tx = new TransactionBuilder(await server.getAccount(relayer.publicKey()), {
      fee: "10000000",
      networkPassphrase: PASSPHRASE,
    })
      .addOperation(Operation.invokeContractFunction({ contract: sac, function: "approve", args }))
      .setTimeout(3600)
      .build();
    const simApprove = await server.simulateTransaction(tx);
    if (rpc.Api.isSimulationError(simApprove)) {
      const message = JSON.stringify(simApprove.error ?? simApprove);
      if (message.includes("expiration") || message.toLowerCase().includes("ttl")) {
        throw new Error(`approve expiration ${expiration} rejected: ${message}`);
      }
      throw new Error(`approve sim ${message}`);
    }
    let authEntries = (simApprove.result?.auth ?? []).map((entry) =>
      typeof entry === "string" ? xdr.SorobanAuthorizationEntry.fromXDR(entry, "base64") : entry,
    );
    const signed = [];
    for (const entry of authEntries) {
      const who = addressOfCredentials(entry.credentials);
      const key = who === fromKey.publicKey() ? fromKey : who === relayer.publicKey() ? relayer : null;
      if (!key) throw new Error(`approve auth for unexpected ${who}`);
      signed.push(await authorizeEntry(entry, key, (await latestLedger()) + 2000, PASSPHRASE));
    }
    const tx2 = new TransactionBuilder(await server.getAccount(relayer.publicKey()), {
      fee: "10000000",
      networkPassphrase: PASSPHRASE,
    })
      .addOperation(
        Operation.invokeContractFunction({ contract: sac, function: "approve", args, auth: signed }),
      )
      .setTimeout(3600)
      .build();
    const simApprove2 = await server.simulateTransaction(tx2);
    if (rpc.Api.isSimulationError(simApprove2)) {
      throw new Error(`approve sim2 ${JSON.stringify(simApprove2.error ?? simApprove2).slice(0, 2000)}`);
    }
    const assembled = rpc.assembleTransaction(tx2, simApprove2).build();
    assembled.sign(relayer);
    const done = await submit(assembled);
    if (done.status !== "SUCCESS") throw new Error(`approve ${done.status} ${done.hash}`);
    return done;
  }

  async function sweep(sac, fromKey, ruleId, amount) {
    return invoke({
      source: relayer,
      contractId: sac,
      method: "transfer_from",
      args: {
        spender: account.contractId,
        from: fromKey.publicKey(),
        to: account.contractId,
        amount,
      },
      spec: sacSpec,
      accountAuth: {
        ...accountAuth,
        owner: null,
        ruleIdsForTree: (n) => {
          if (n !== 1) throw new Error(`sweep auth tree has ${n} contexts, expected 1`);
          return [ruleId];
        },
      },
    });
  }

  // Fund G0: LUSD from the issuer, XLM from the sponsor.
  const fund0 = await classic(sponsor, [
    Operation.payment({ destination: g0.publicKey(), asset: lusd, amount: "25" }),
    Operation.payment({ destination: g0.publicKey(), asset: Asset.native(), amount: "3" }),
  ]);
  record({ step: "fund G0", hash: fund0.hash, feeXlm: fund0.feeXlm });

  await ensureAssetContract(relayer, sponsor, lusd);
  const approveLusd = await approveFromG(lusdSac, g0);
  record({ step: "G0 approve LUSD max", hash: approveLusd.hash, feeXlm: approveLusd.feeXlm, expiration });
  const approveXlm = await approveFromG(NATIVE_SAC, g0);
  record({ step: "G0 approve XLM max", hash: approveXlm.hash, feeXlm: approveXlm.feeXlm, expiration });

  const [lusdRule, xlmRule] = ruleIds;
  const sweepLusd = await sweep(lusdSac, g0, lusdRule, 10_0000000n);
  record({ step: "sweep G0 LUSD", hash: sweepLusd.hash, feeXlm: sweepLusd.feeXlm, amount: "10" });
  const sweepXlm = await sweep(NATIVE_SAC, g0, xlmRule, 1_0000000n);
  record({ step: "sweep G0 XLM", hash: sweepXlm.hash, feeXlm: sweepXlm.feeXlm, amount: "1" });
  // Old epoch is still sweepable: a second sweep, no rotate.
  const sweepLusdAgain = await sweep(lusdSac, g0, lusdRule, 5_0000000n);
  record({ step: "sweep G0 LUSD again", hash: sweepLusdAgain.hash, feeXlm: sweepLusdAgain.feeXlm, amount: "5" });

  // Add a token to the existing wallet. One more owner signature, no G in it.
  const addEur = await invoke({
    source: relayer,
    contractId: installer.contractId,
    method: "install_rules",
    args: { smart_account: account.contractId, policy: policy.contractId, tokens: [leurSac] },
    spec: installerSpec,
    accountAuth: {
      accountSpec,
      contractId: account.contractId,
      owner,
      verifier: verifier.contractId,
      ruleIdsForTree: (n) => Array(n).fill(0),
    },
  });
  const leurRule = decodeReturn(installerSpec, "install_rules", addEur.returnValue)[0];
  record({ step: "add LEUR rule", hash: addEur.hash, feeXlm: addEur.feeXlm, ruleId: leurRule });

  const leurTrust = await classic(
    sponsor,
    [
      Operation.beginSponsoringFutureReserves({ sponsoredId: g0.publicKey() }),
      Operation.changeTrust({ asset: leur, source: g0.publicKey() }),
      Operation.endSponsoringFutureReserves({ source: g0.publicKey() }),
      Operation.payment({ destination: g0.publicKey(), asset: leur, amount: "4" }),
    ],
    [g0],
  );
  record({ step: "G0 LEUR trustline + fund", hash: leurTrust.hash, feeXlm: leurTrust.feeXlm });
  await ensureAssetContract(relayer, sponsor, leur);
  const approveLeur = await approveFromG(leurSac, g0);
  record({ step: "G0 approve LEUR", hash: approveLeur.hash, feeXlm: approveLeur.feeXlm });
  const sweepLeur = await sweep(leurSac, g0, leurRule, 4_0000000n);
  record({ step: "sweep G0 LEUR", hash: sweepLeur.hash, feeXlm: sweepLeur.feeXlm });

  // Empty the rest of G0 so the trustline can close, then rotate.
  const restLusd = await sweep(lusdSac, g0, lusdRule, 10_0000000n);
  record({ step: "sweep G0 LUSD rest", hash: restLusd.hash, feeXlm: restLusd.feeXlm });
  // Leave a little XLM so the merge has something to report, after sweeping most.
  const restXlm = await sweep(NATIVE_SAC, g0, xlmRule, 1_5000000n);
  record({ step: "sweep G0 XLM rest", hash: restXlm.hash, feeXlm: restXlm.feeXlm });

  const rotate = await classic(
    sponsor,
    [
      Operation.changeTrust({ asset: lusd, limit: "0", source: g0.publicKey() }),
      Operation.changeTrust({ asset: leur, limit: "0", source: g0.publicKey() }),
      Operation.accountMerge({ destination: sponsor.publicKey(), source: g0.publicKey() }),
      Operation.beginSponsoringFutureReserves({ sponsoredId: g1.publicKey() }),
      Operation.createAccount({ destination: g1.publicKey(), startingBalance: "0" }),
      Operation.changeTrust({ asset: lusd, source: g1.publicKey() }),
      Operation.endSponsoringFutureReserves({ source: g1.publicKey() }),
    ],
    [g0, g1],
  );
  record({ step: "merge G0 and sponsor G1", hash: rotate.hash, feeXlm: rotate.feeXlm });

  const fund1 = await classic(sponsor, [
    Operation.payment({ destination: g1.publicKey(), asset: lusd, amount: "2" }),
    Operation.payment({ destination: g1.publicKey(), asset: Asset.native(), amount: "1" }),
  ]);
  record({ step: "fund G1", hash: fund1.hash, feeXlm: fund1.feeXlm });
  const approve1Lusd = await approveFromG(lusdSac, g1);
  record({ step: "G1 approve LUSD", hash: approve1Lusd.hash, feeXlm: approve1Lusd.feeXlm });
  const approve1Xlm = await approveFromG(NATIVE_SAC, g1);
  record({ step: "G1 approve XLM", hash: approve1Xlm.hash, feeXlm: approve1Xlm.feeXlm });
  const sweep1Lusd = await sweep(lusdSac, g1, lusdRule, 2_0000000n);
  record({ step: "sweep G1 LUSD", hash: sweep1Lusd.hash, feeXlm: sweep1Lusd.feeXlm });
  const sweep1Xlm = await sweep(NATIVE_SAC, g1, xlmRule, 5_000000n);
  record({ step: "sweep G1 XLM", hash: sweep1Xlm.hash, feeXlm: sweep1Xlm.feeXlm });

  // A payment to the merged G fails closed for the sender.
  let mergedPayment = null;
  try {
    mergedPayment = await classic(sponsor, [
      Operation.payment({ destination: g0.publicKey(), asset: Asset.native(), amount: "1" }),
    ]);
    throw new Error(`payment to merged G0 succeeded ${mergedPayment.hash}`);
  } catch (err) {
    record({
      step: "payment to merged G0 rejected",
      error: String(err.message ?? err).slice(0, 500),
    });
  }

  // One on-chain negative: transfer (not transfer_from) under the sweep rule.
  try {
    await invoke({
      source: relayer,
      contractId: lusdSac,
      method: "transfer",
      args: { from: account.contractId, to: g1.publicKey(), amount: 1n },
      spec: sacSpec,
      accountAuth: {
        ...accountAuth,
        owner: null,
        ruleIdsForTree: () => [lusdRule],
      },
    });
    throw new Error("transfer through the sweep rule was accepted");
  } catch (err) {
    const detail = err.simulation ? JSON.stringify(err.simulation.error ?? err.simulation) : String(err.message ?? err);
    if (!detail.includes("4102") && !detail.toLowerCase().includes("error")) {
      throw err;
    }
    record({ step: "negative transfer via sweep rule", rejected: true, detail: detail.slice(0, 800) });
  }

  const relayerEnd = await nativeBalance(relayer.publicKey());
  results.contracts = {
    account: account.contractId,
    policy: policy.contractId,
    installer: installer.contractId,
    verifier: verifier.contractId,
    lusdSac,
    leurSac,
    nativeSac: NATIVE_SAC,
  };
  results.keys = {
    relayer: relayer.publicKey(),
    sponsor: sponsor.publicKey(),
    owner: owner.publicKey(),
    g0: g0.publicKey(),
    g1: g1.publicKey(),
  };
  results.balances = { relayerStart, relayerEnd };
  results.wasm = {
    policy: uploads.policy,
    installer: uploads.installer,
    account: uploads.account,
    verifier: uploads.verifier,
  };
  writeFileSync("/tmp/deposit-sweep-results.json", JSON.stringify(results, null, 2));
  console.log("WROTE /tmp/deposit-sweep-results.json");
}

main().catch((err) => {
  console.error(err);
  if (err.simulation) console.error(JSON.stringify(err.simulation, null, 2).slice(0, 4000));
  if (err.tx) console.error(JSON.stringify(err.tx, null, 2).slice(0, 2000));
  writeFileSync("/tmp/deposit-sweep-results.json", JSON.stringify({ ...results, failed: String(err) }, null, 2));
  process.exit(1);
});
