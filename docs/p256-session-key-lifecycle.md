# Raw P-256 Session-Key Lifecycle & Threat Model

This document defines a safe, implementable lifecycle and threat model for ephemeral **raw P-256 session keys** across browser and native-mobile clients, distinct from **WebAuthn owner passkeys**.

---

## 1. Raw P-256 Session Keys vs. WebAuthn Owner Passkeys

| Property | WebAuthn Owner Passkey | Ephemeral Raw P-256 Session Key |
| :--- | :--- | :--- |
| **Role** | Root account authority / policy admin | Scoped, time-bounded session signer |
| **Storage** | Platform authenticator (iCloud Keychain, Google Password Manager, hardware key) | Non-extractable `CryptoKey` in IndexedDB (browser) or Secure Enclave / Android Keystore (native) |
| **Authorization** | User presence + user verification (biometric/PIN) | Programmatic signing within on-chain rule limits |
| **Authority** | Can add/remove rules, rotate owners, revoke sessions | Restricted to allowed target contracts, methods, `valid_until`, and spending caps |

---

## 2. Browser Lifecycle (Web Crypto + IndexedDB)

### Generation & Non-Extractable Persistence
- Generate an ECDSA P-256 keypair with `extractable: false` using `crypto.subtle.generateKey`.
- Store the `CryptoKeyPair` (or `privateKey` handle + public key SPKI/raw bytes) directly in **IndexedDB** via structured cloning — **never** export the private key.
- Note: Web Crypto `extractable: false` prevents raw key bytes from being read by JS, but it is **not** guaranteed to be hardware-backed across all browsers/OSes.

```ts
// 1. Generate non-extractable P-256 session key
const keyPair = await crypto.subtle.generateKey(
  { name: 'ECDSA', namedCurve: 'P-256' },
  false, // non-extractable
  ['sign', 'verify'],
);

// 2. Export only the public key (65-byte uncompressed SEC1 or raw X/Y) for on-chain verifier registration
const rawPubKey = new Uint8Array(await crypto.subtle.exportKey('raw', keyPair.publicKey));

// 3. Persist CryptoKey handle in IndexedDB (structured clone, no private key export)
await idbPut('session_keys', {
  id: sessionId,
  privateKey: keyPair.privateKey,
  publicKey: rawPubKey,
  validUntilLedger,
  createdAt: Date.now(),
});
```

### Signing & Ledger-Expiry Check
```ts
async function signWithSession(sessionId: string, payloadHash: Uint8Array, currentLedger: number) {
  const record = await idbGet('session_keys', sessionId);
  if (!record || currentLedger >= record.validUntilLedger) {
    throw new Error('Session key missing or expired');
  }
  const sig = await crypto.subtle.sign(
    { name: 'ECDSA', hash: 'SHA-256' },
    record.privateKey,
    payloadHash,
  );
  return new Uint8Array(sig);
}
```

### Cleanup of Expired Entries
```ts
async function cleanupExpiredSessions(currentLedger: number) {
  const all = await idbGetAll('session_keys');
  for (const entry of all) {
    if (currentLedger >= entry.validUntilLedger) {
      await idbDelete('session_keys', entry.id);
    }
  }
}
```

---

## 3. Native Mobile Custody

- **iOS:** Store session keys in the **Apple Secure Enclave** (`kSecAttrTokenIDSecureEnclave`) with `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` ([Apple Secure Enclave](https://developer.apple.com/documentation/Security/protecting-keys-with-the-secure-enclave)).
- **Android:** Use **Android Keystore** (StrongBox / TEE-backed P-256 key) bound to app signing identity.

---

## 4. On-Chain Rule Creation, Renewal & Revocation

1. **Owner Authorization:** The WebAuthn owner passkey signs the transaction that registers the raw P-256 public key with explicit on-chain constraints:
   - **Target contracts & methods:** Allowlist only required contract addresses and function symbols.
   - **Duration (`valid_until`):** Short-lived ledger window (e.g., 1–24 hours).
   - **Spending / value caps:** Per-call and cumulative limits.
2. **Authoritative State:** **On-chain `valid_until` and rule removal are strictly authoritative.** Local deletion (`logout` / `idbDelete`) only removes the client handle; it does **not** revoke on-chain authority if a key was somehow compromised prior to deletion.
3. **Early Revocation & Failed Revocation:**
   - Explicit revocation submits an on-chain rule-removal transaction signed by the owner passkey.
   - If the revocation transaction fails or is dropped, the UI must surface a clear warning and retry prompt rather than assuming the session is revoked.

---

## 5. Threat Model & Edge Cases

| Threat / Edge Case | Mitigation |
| :--- | :--- |
| **XSS / Malicious Script** | `extractable: false` blocks raw private key exfiltration, **but** an active XSS payload can still call `crypto.subtle.sign()` within the session's on-chain limits. Mitigation: strict CSP, short `valid_until`, tight method/spending caps. |
| **Cleared Browser Data** | IndexedDB is wiped; user simply authorizes a new ephemeral session key with their WebAuthn owner passkey. |
| **Multiple Tabs / Devices** | Each device/browser profile generates its own ephemeral session key; do not sync raw session keys across devices. |
| **Ledger vs. Wall-Clock Drift** | Convert wall-clock TTL to Soroban ledger sequence using conservative ~5s/ledger estimates and always compare against live `currentLedger` before signing. |

---

## 6. References

- [MDN Web Crypto API (`SubtleCrypto`)](https://developer.mozilla.org/en-US/docs/Web/API/SubtleCrypto)
- [Google Passkey Management](https://support.google.com/chrome/answer/13168025?hl=en-GB)
- [Google Passkey User Journeys & Revocation UX](https://developers.google.com/identity/passkeys/ux/user-journeys)
- [Apple Secure Enclave Documentation](https://developer.apple.com/documentation/Security/protecting-keys-with-the-secure-enclave)
