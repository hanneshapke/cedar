'use strict';

// Sealing a secret to the server's key before it leaves the browser, so that it is not readable
// on the way even where TLS ends before Cedar (a proxy, a tunnel) and is not in any request log:
// HPKE (RFC 9180, base mode) with the X-Wing KEM (ML-KEM-768 and X25519 together, so it holds
// against a quantum computer as long as either does), HKDF-SHA256 and AES-256-GCM. The same
// scheme as cedar-vault's `pq::seal`; a test opens what this file seals.
//
// ML-KEM, X25519, HMAC and AES-GCM are the browser's own (WebCrypto). SHA3-256, which X-Wing
// mixes its two shared secrets with, is not in WebCrypto, so it is here. A browser without
// ML-KEM can't seal: `available()` says so, and the caller then sends the value as the
// connection carries it.

const cedarSeal = (() => {
  const enc = new TextEncoder();
  const KEM_ID = 0x647a;
  const ML_KEM_PUBLIC = 1184;
  const PUBLIC_LEN = ML_KEM_PUBLIC + 32;
  // "\.//^\", X-Wing's label.
  const XWING_LABEL = new Uint8Array([0x5c, 0x2e, 0x2f, 0x2f, 0x5e, 0x5c]);

  function concat(...parts) {
    const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of parts) { out.set(p, at); at += p.length; }
    return out;
  }

  // -- SHA3-256 (FIPS 202) ----------------------------------------------------------------------

  const RC = [
    0x0000000000000001n, 0x0000000000008082n, 0x800000000000808an, 0x8000000080008000n, 0x000000000000808bn, 0x0000000080000001n,
    0x8000000080008081n, 0x8000000000008009n, 0x000000000000008an, 0x0000000000000088n, 0x0000000080008009n, 0x000000008000000an,
    0x000000008000808bn, 0x800000000000008bn, 0x8000000000008089n, 0x8000000000008003n, 0x8000000000008002n, 0x8000000000000080n,
    0x000000000000800an, 0x800000008000000an, 0x8000000080008081n, 0x8000000000008080n, 0x0000000080000001n, 0x8000000080008008n,
  ];
  // How far each lane is rotated, by its index x + 5y.
  const ROT = [0, 1, 62, 28, 27, 36, 44, 6, 55, 20, 3, 10, 43, 25, 39, 41, 45, 15, 21, 8, 18, 2, 61, 56, 14];
  const MASK = (1n << 64n) - 1n;
  const rotl = (x, n) => (n === 0 ? x : ((x << BigInt(n)) | (x >> BigInt(64 - n))) & MASK);

  function keccakF(s) {
    const c = new Array(5);
    const b = new Array(25);
    for (let round = 0; round < 24; round++) {
      for (let x = 0; x < 5; x++) c[x] = s[x] ^ s[x + 5] ^ s[x + 10] ^ s[x + 15] ^ s[x + 20];
      for (let x = 0; x < 5; x++) {
        const d = c[(x + 4) % 5] ^ rotl(c[(x + 1) % 5], 1);
        for (let y = 0; y < 25; y += 5) s[x + y] ^= d;
      }
      for (let x = 0; x < 5; x++) {
        for (let y = 0; y < 5; y++) b[y + ((2 * x + 3 * y) % 5) * 5] = rotl(s[x + 5 * y], ROT[x + 5 * y]);
      }
      for (let y = 0; y < 25; y += 5) {
        for (let x = 0; x < 5; x++) s[x + y] = b[x + y] ^ (~b[((x + 1) % 5) + y] & MASK & b[((x + 2) % 5) + y]);
      }
      s[0] ^= RC[round];
    }
  }

  function sha3_256(message) {
    const rate = 136;
    const padded = new Uint8Array(Math.ceil((message.length + 1) / rate) * rate);
    padded.set(message);
    padded[message.length] ^= 0x06;
    padded[padded.length - 1] ^= 0x80;
    const state = new Array(25).fill(0n);
    const view = new DataView(padded.buffer);
    for (let at = 0; at < padded.length; at += rate) {
      for (let i = 0; i < rate / 8; i++) state[i] ^= view.getBigUint64(at + 8 * i, true);
      keccakF(state);
    }
    const out = new Uint8Array(32);
    const o = new DataView(out.buffer);
    for (let i = 0; i < 4; i++) o.setBigUint64(8 * i, state[i], true);
    return out;
  }

  // -- HKDF-SHA256, as HPKE labels it -----------------------------------------------------------

  async function hmac(key, data) {
    // An empty salt is a key of zeros, which WebCrypto (unlike HMAC) wants spelled out.
    const raw = key.length ? key : new Uint8Array(32);
    const k = await crypto.subtle.importKey('raw', raw, { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
    return new Uint8Array(await crypto.subtle.sign('HMAC', k, data));
  }

  const SUITE = concat(enc.encode('HPKE'), new Uint8Array([KEM_ID >> 8, KEM_ID & 0xff, 0x00, 0x01, 0x00, 0x02]));
  const V1 = enc.encode('HPKE-v1');

  const labeledExtract = (salt, label, ikm) => hmac(salt, concat(V1, SUITE, enc.encode(label), ikm));

  async function labeledExpand(prk, label, info, length) {
    // One block is enough: nothing asked for here is longer than a SHA-256 output.
    const block = await hmac(prk, concat(new Uint8Array([0, length]), V1, SUITE, enc.encode(label), info, new Uint8Array([1])));
    return block.slice(0, length);
  }

  // -- X-Wing -----------------------------------------------------------------------------------

  async function encapsulate(publicKey) {
    const pkM = publicKey.slice(0, ML_KEM_PUBLIC);
    const pkX = publicKey.slice(ML_KEM_PUBLIC);
    const kem = await crypto.subtle.importKey('raw-public', pkM, { name: 'ML-KEM-768' }, false, ['encapsulateBits']);
    const { sharedKey, ciphertext } = await crypto.subtle.encapsulateBits({ name: 'ML-KEM-768' }, kem);
    const mine = await crypto.subtle.generateKey({ name: 'X25519' }, true, ['deriveBits']);
    const theirs = await crypto.subtle.importKey('raw', pkX, { name: 'X25519' }, false, []);
    const ssX = new Uint8Array(await crypto.subtle.deriveBits({ name: 'X25519', public: theirs }, mine.privateKey, 256));
    const ctX = new Uint8Array(await crypto.subtle.exportKey('raw', mine.publicKey));
    const shared = sha3_256(concat(new Uint8Array(sharedKey), ssX, ctX, pkX, XWING_LABEL));
    return { shared, enc: concat(new Uint8Array(ciphertext), ctX) };
  }

  // -- what the pages call ----------------------------------------------------------------------

  let supported = null;

  /** Whether this browser can seal: it has ML-KEM and X25519, and the page is a secure context. */
  async function available() {
    if (supported !== null) return supported;
    try {
      if (!globalThis.isSecureContext || typeof crypto.subtle.encapsulateBits !== 'function') throw new Error('no ML-KEM');
      await crypto.subtle.generateKey({ name: 'ML-KEM-768' }, false, ['encapsulateBits', 'decapsulateBits']);
      await crypto.subtle.generateKey({ name: 'X25519' }, false, ['deriveBits']);
      supported = true;
    } catch {
      supported = false;
    }
    return supported;
  }

  const fromB64 = (text) => Uint8Array.from(atob(text), (c) => c.charCodeAt(0));
  function toB64(bytes) {
    let s = '';
    for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
    return btoa(s);
  }

  /**
   * Seal `value` (anything JSON can hold) to `key`, as `GET /api/credentials/sealing-key` gives
   * it: `{ key_id, public_key, info }`. The result goes in a request as `sealed`.
   */
  async function seal(key, value) {
    const publicKey = fromB64(key.public_key);
    if (publicKey.length !== PUBLIC_LEN) throw new Error('unexpected sealing key');
    const { shared, enc: encapsulation } = await encapsulate(publicKey);
    const empty = new Uint8Array(0);
    const context = concat(
      new Uint8Array([0]),
      await labeledExtract(empty, 'psk_id_hash', empty),
      await labeledExtract(empty, 'info_hash', enc.encode(key.info)),
    );
    const secret = await labeledExtract(shared, 'secret', empty);
    const aeadKey = await labeledExpand(secret, 'key', context, 32);
    const nonce = await labeledExpand(secret, 'base_nonce', context, 12);
    const aes = await crypto.subtle.importKey('raw', aeadKey, 'AES-GCM', false, ['encrypt']);
    const sealed = await crypto.subtle.encrypt(
      { name: 'AES-GCM', iv: nonce, additionalData: enc.encode(key.key_id) },
      aes,
      enc.encode(JSON.stringify(value)),
    );
    return { key_id: key.key_id, enc: toB64(encapsulation), ciphertext: toB64(new Uint8Array(sealed)) };
  }

  return { available, seal, sha3_256 };
})();
