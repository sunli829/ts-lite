/**
 * Cryptographic primitives, key management, and secure randomness (`crypto`).
 *
 * Provides Node.js-compatible hashing (`createHash`, `hash`), HMAC, symmetric
 * encryption/decryption (`Cipheriv`, `Decipheriv`), digital signatures
 * (`Sign`, `Verify`, `sign`, `verify`), RSA encryption, ECDH/Diffie-Hellman key
 * agreement, asymmetric/symmetric key generation (`KeyObject`), key derivation
 * (`pbkdf2`, `hkdf`, `scrypt`), and CSPRNG helpers (`randomBytes`, `randomUUID`,
 * `randomInt`, `timingSafeEqual`).
 *
 * @module
 * @example
 * ```ts
 * import * as crypto from "crypto";
 *
 * const digest = crypto.createHash("sha256").update("hello").digest("hex");
 * const id = crypto.randomUUID();
 * ```
 */

import * as _crypto from "native:crypto";
import { Buffer } from "buffer";

/** RSA padding and PSS salt-length constants exposed on {@link constants}. */
export interface CryptoConstants {
  /** PKCS#1 v1.5 padding (`1`). */
  RSA_PKCS1_PADDING: number;
  /** No padding (`3`). */
  RSA_NO_PADDING: number;
  /** PKCS#1 OAEP padding (`4`). */
  RSA_PKCS1_OAEP_PADDING: number;
  /** PKCS#1 PSS padding (`6`). */
  RSA_PKCS1_PSS_PADDING: number;
  /** PSS salt length equal to the digest size (`-1`). */
  RSA_PSS_SALTLEN_DIGEST: number;
  /** Maximum valid PSS salt length when signing (`-2`). */
  RSA_PSS_SALTLEN_MAX_SIGN: number;
  /** Automatic PSS salt length detection (`-2`). */
  RSA_PSS_SALTLEN_AUTO: number;
}

/** Cryptographic padding and RSA-PSS parameter constants. */
export const constants: CryptoConstants = {
  RSA_PKCS1_PADDING: 1,
  RSA_NO_PADDING: 3,
  RSA_PKCS1_OAEP_PADDING: 4,
  RSA_PKCS1_PSS_PADDING: 6,
  RSA_PSS_SALTLEN_DIGEST: -1,
  RSA_PSS_SALTLEN_MAX_SIGN: -2,
  RSA_PSS_SALTLEN_AUTO: -2,
};

/** Options for {@link createHash}, {@link Hash}, and {@link Hash.copy}. */
export interface HashOptions {
  /** Desired output length in bytes for extendable-output functions (XOFs) such as SHAKE. */
  outputLength?: number;
}

/** Options for {@link createCipheriv}, {@link createDecipheriv}, {@link Cipheriv}, and {@link Decipheriv}. */
export interface CipherOptions {
  /** Authentication tag length in bytes for AEAD cipher modes (e.g. GCM/CCM). */
  authTagLength?: number;
}

/** Options accepted by {@link Cipheriv.setAAD} and {@link Decipheriv.setAAD}. */
export interface SetAADOptions {
  /** Plaintext length in bytes, required by CCM mode. */
  plaintextLength?: number;
}

/** Tuning parameters for {@link scrypt} and {@link scryptSync}. */
export interface ScryptOptions {
  /** CPU/memory cost parameter (power of two, defaults to `16384`). Alias: `cost`. */
  N?: number;
  /** Alias for `N` (CPU/memory cost parameter). */
  cost?: number;
  /** Block size parameter (defaults to `8`). Alias: `blockSize`. */
  r?: number;
  /** Alias for `r` (block size parameter). */
  blockSize?: number;
  /** Parallelization parameter (defaults to `1`). Alias: `parallelization`. */
  p?: number;
  /** Alias for `p` (parallelization parameter). */
  parallelization?: number;
  /** Memory upper bound in bytes (defaults to `32 MiB`). */
  maxmem?: number;
}

/** Serialization options for {@link KeyObject.export} and key-pair generation. */
export interface KeyExportOptions {
  /** Key encoding type (e.g. `"spki"`, `"pkcs1"`, `"pkcs8"`, `"sec1"`). */
  type?: string;
  /** Output container format (`"pem"` or `"der"`). */
  format?: string;
}

/** Configuration options for {@link generateKeyPair}, {@link generateKeyPairSync}, and {@link generateKeyPairPemSync}. */
export interface KeyPairOptions {
  /** RSA key size in bits (defaults to `2048`). */
  modulusLength?: number;
  /** Elliptic curve name for EC key pairs (e.g. `"prime256v1"`, `"secp384r1"`). */
  namedCurve?: string;
  /** Encoding options for the generated public key. */
  publicKeyEncoding?: KeyExportOptions;
  /** Encoding options for the generated private key. */
  privateKeyEncoding?: KeyExportOptions;
}

/** Configuration options for {@link generateKey} and {@link generateKeySync}. */
export interface GenerateKeyOptions {
  /** Desired symmetric key length in bits (for `"aes"`, must be `128`, `192`, or `256`). */
  length: number;
}

/** Algorithm-specific metadata exposed on {@link KeyObject.asymmetricKeyDetails}. */
export interface AsymmetricKeyDetails {
  /** RSA modulus length in bits. */
  modulusLength?: number;
  /** RSA public exponent (typically `65537`). */
  publicExponent?: number;
  /** Elliptic curve name for EC keys. */
  namedCurve?: string;
}

/** Structured key input object with optional padding, PSS, DSA, and OAEP parameters. */
export interface KeyObjectInput {
  /** Key material as a PEM string, raw/DER `Buffer`, or {@link KeyObject}. */
  key: string | Buffer | KeyObject;
  /** Input encoding format (`"pem"` or `"der"`). */
  format?: string;
  /** Key container type (e.g. `"pkcs8"`, `"spki"`, `"pkcs1"`). */
  type?: string;
  /** RSA padding mode constant (see {@link constants}). */
  padding?: number;
  /** RSA-PSS salt length in bytes or one of `constants.RSA_PSS_SALTLEN_*`. */
  saltLength?: number;
  /** Signature encoding for ECDSA (`"der"` or `"ieee-p1363"`). */
  dsaEncoding?: string;
  /** Hash algorithm used with RSA-OAEP padding (defaults to `"sha1"`). */
  oaepHash?: string;
  /** Optional RSA-OAEP label bytes. */
  oaepLabel?: string | Buffer;
}

/** Options object passed to {@link diffieHellman}. */
export interface DiffieHellmanOptions {
  /** Local party's private key. */
  privateKey: string | Buffer | KeyObject;
  /** Peer's public key. */
  publicKey: string | Buffer | KeyObject;
}

/** Asymmetric key pair returned as {@link KeyObject} instances. */
export interface KeyPairResult {
  /** Generated public key object. */
  publicKey: KeyObject;
  /** Generated private key object. */
  privateKey: KeyObject;
}

/** Asymmetric key pair returned as PEM-encoded strings. */
export interface PemKeyPairResult {
  /** PEM-encoded public key string. */
  publicKey: string;
  /** PEM-encoded private key string. */
  privateKey: string;
}

/** Binary-compatible input accepted by most cryptographic functions. */
export type BinaryLike = string | Buffer;
/** Flexible key input accepted by asymmetric signing, verification, encryption, and key APIs. */
export type KeyInput = string | Buffer | KeyObject | KeyObjectInput;

function toBytes(data: BinaryLike | KeyObject | null | undefined, encoding?: string): u8[] {
  if (data === null || data === undefined) {
    return [];
  }
  if (data instanceof Buffer) {
    return data._raw();
  }
  if (data instanceof KeyObject) {
    return data._bytes;
  }
  return Buffer.from(data, encoding !== undefined ? encoding : "utf8")._raw();
}

interface ExtractedKey {
  bytes: u8[];
  format: string;
  padding: number;
  saltLength: number;
  dsaEncoding: string;
  oaepHash: string;
  oaepLabel: u8[];
}

function extractKeyInput(key: KeyInput): ExtractedKey {
  let bytes: u8[] = [];
  let format = "pem";
  let padding: number = 0;
  let saltLength: number = -2;
  let dsaEncoding = "der";
  let oaepHash = "sha1";
  let oaepLabel: u8[] = [];

  if (key instanceof KeyObject) {
    bytes = key._bytes;
    format = key._format;
  } else if (key instanceof Buffer) {
    bytes = key._raw();
    format = "pem";
  } else if (typeof key === "string") {
    bytes = Buffer.from(key, "utf8")._raw();
    format = "pem";
  } else {
    const inner = key.key;
    if (inner instanceof KeyObject) {
      bytes = inner._bytes;
      format = inner._format;
    } else if (inner instanceof Buffer) {
      bytes = inner._raw();
    } else {
      bytes = Buffer.from(inner, "utf8")._raw();
    }
    if (key.format !== undefined) format = key.format;
    if (key.padding !== undefined) padding = f64(Math.trunc(key.padding));
    if (key.saltLength !== undefined) saltLength = f64(Math.trunc(key.saltLength));
    if (key.dsaEncoding !== undefined) dsaEncoding = key.dsaEncoding;
    if (key.oaepHash !== undefined) oaepHash = key.oaepHash;
    if (key.oaepLabel !== undefined) oaepLabel = toBytes(key.oaepLabel, "utf8");
  }
  return { bytes, format, padding, saltLength, dsaEncoding, oaepHash, oaepLabel };
}

/**
 * Represents a symmetric (`"secret"`) or asymmetric (`"public"` / `"private"`) cryptographic key.
 *
 * Instances are created by {@link createSecretKey}, {@link createPrivateKey},
 * {@link createPublicKey}, {@link generateKeySync}, {@link generateKey},
 * {@link generateKeyPairSync}, and {@link generateKeyPair}. Use {@link export},
 * {@link exportPem}, or {@link exportDer} to serialize key material for storage or transport.
 *
 * @example
 * ```ts
 * import { generateKeyPairSync } from "crypto";
 *
 * const { publicKey, privateKey } = generateKeyPairSync("ec", {
 *   namedCurve: "prime256v1",
 * });
 * console.log(publicKey.type, publicKey.asymmetricKeyType, publicKey.asymmetricKeyDetails);
 * const pem = publicKey.exportPem();
 * ```
 */
export class KeyObject {
  /** Key category: `"secret"`, `"public"`, or `"private"`. */
  type: string;
  /** Algorithm identifier for asymmetric keys (e.g. `"rsa"`, `"ec"`, `"ed25519"`, `"x25519"`), or `undefined` for secret keys. */
  asymmetricKeyType: string | undefined;
  /** Size of a symmetric secret key in bytes, or `undefined` for asymmetric keys. */
  symmetricKeySize: number | undefined;
  /** Algorithm-specific key parameters for asymmetric keys, or `undefined` for secret keys. */
  asymmetricKeyDetails: AsymmetricKeyDetails | undefined;
  _bytes: u8[];
  _format: string;

  /**
   * Constructs a `KeyObject` from serialized key bytes and metadata.
   *
   * @param keyType - `"secret"`, `"public"`, or `"private"`.
   * @param bytes - Raw or encoded key bytes.
   * @param format - Internal encoding format (`"raw"`, `"pem"`, or `"der"`).
   * @param asymType - Asymmetric key algorithm name, if applicable.
   * @param modulusLength - RSA modulus length in bits, if applicable.
   * @param namedCurve - EC named curve, if applicable.
   */
  constructor(
    keyType: string,
    bytes: u8[],
    format: string,
    asymType?: string,
    modulusLength?: number,
    namedCurve?: string
  ) {
    this.type = keyType;
    this._bytes = bytes;
    this._format = format;
    if (keyType === "secret") {
      this.symmetricKeySize = f64(bytes.length);
      this.asymmetricKeyType = undefined;
      this.asymmetricKeyDetails = undefined;
    } else {
      this.symmetricKeySize = undefined;
      this.asymmetricKeyType = asymType;
      if (asymType === "rsa" && modulusLength !== undefined && modulusLength > 0) {
        this.asymmetricKeyDetails = { modulusLength: modulusLength, publicExponent: 65537 };
      } else if (asymType === "ec" && namedCurve !== undefined && namedCurve.length > 0) {
        this.asymmetricKeyDetails = { namedCurve: namedCurve };
      } else {
        this.asymmetricKeyDetails = {};
      }
    }
  }

  /**
   * Exports the key material.
   *
   * For `"secret"` keys, ignores `options` and returns the raw secret bytes as a `Buffer`.
   * For asymmetric keys, defaults to `format: "pem"` and `type: "spki"` (public) or
   * `type: "pkcs8"` (private). Pass `{ format: "der" }` to obtain binary DER bytes as a `Buffer`.
   *
   * @param options - Optional export `type` (e.g. `"spki"`, `"pkcs8"`, `"pkcs1"`, `"sec1"`) and `format` (`"pem"` or `"der"`).
   * @returns Exported key as a PEM `string` or raw/DER `Buffer`.
   * @throws {Error} If the requested `type` or `format` is unsupported for this key algorithm.
   * @example
   * ```ts
   * import { generateKeyPairSync } from "crypto";
   *
   * const { publicKey, privateKey } = generateKeyPairSync("ed25519");
   * const spkiDer = publicKey.export({ type: "spki", format: "der" });
   * const pkcs8Pem = privateKey.export({ type: "pkcs8", format: "pem" });
   * ```
   */
  export(options?: KeyExportOptions): BinaryLike {
    if (this.type === "secret") {
      return new Buffer(this._bytes);
    }
    let outType = this.type === "private" ? "pkcs8" : "spki";
    let outFormat = "pem";
    if (options !== undefined) {
      if (options.type !== undefined) outType = options.type;
      if (options.format !== undefined) outFormat = options.format;
    }
    const raw = _crypto.exportKey(
      this._bytes,
      this.type === "private",
      this._format,
      outType,
      outFormat
    );
    const buf = new Buffer(raw);
    if (outFormat === "der") {
      return buf;
    }
    return buf.toString("utf8");
  }

  /**
   * Exports an asymmetric key as a PEM-encoded string.
   *
   * @param type - Optional key encoding type (defaults to `"pkcs8"` for private, `"spki"` for public).
   * @returns PEM-encoded key string.
   */
  exportPem(type?: string): string {
    const outType = type !== undefined ? type : this.type === "private" ? "pkcs8" : "spki";
    const raw = _crypto.exportKey(
      this._bytes,
      this.type === "private",
      this._format,
      outType,
      "pem"
    );
    return new Buffer(raw).toString("utf8");
  }

  /**
   * Exports the key in binary DER format (or raw bytes for secret keys).
   *
   * @param type - Optional key encoding type (defaults to `"pkcs8"` for private, `"spki"` for public).
   * @returns `Buffer` containing the DER-encoded or raw key bytes.
   */
  exportDer(type?: string): Buffer {
    if (this.type === "secret") {
      return new Buffer(this._bytes);
    }
    const outType = type !== undefined ? type : this.type === "private" ? "pkcs8" : "spki";
    const raw = _crypto.exportKey(
      this._bytes,
      this.type === "private",
      this._format,
      outType,
      "der"
    );
    return new Buffer(raw);
  }
}

function makeKeyObjectFromBytes(bytes: u8[], isPrivate: boolean, format: string): KeyObject {
  const meta = _crypto.inspectKey(bytes, isPrivate, format);
  const parts = meta.split("|");
  const kType = parts[0];
  const asymType = parts[1];
  const modLen = parts.length > 2 ? Number(parts[2]) : 0;
  const curve = parts.length > 3 ? parts[3] : "";
  return new KeyObject(kType, bytes, format, asymType, modLen, curve);
}

/**
 * Creates a symmetric (`"secret"`) {@link KeyObject} from raw key material.
 *
 * The resulting `KeyObject` can be passed to {@link createHmac}, {@link createCipheriv},
 * and {@link createDecipheriv}.
 *
 * @param key - Secret key bytes as a `Buffer` or string.
 * @param encoding - Optional character encoding when `key` is a string (defaults to `"utf8"`).
 * @returns A secret {@link KeyObject} with `type === "secret"`.
 * @example
 * ```ts
 * import { createSecretKey, randomBytes } from "crypto";
 *
 * const secret = createSecretKey(randomBytes(32));
 * console.log(secret.type, secret.symmetricKeySize); // "secret", 32
 * ```
 */
export function createSecretKey(key: BinaryLike, encoding?: string): KeyObject {
  const bytes = toBytes(key, encoding);
  return new KeyObject("secret", bytes, "raw");
}

/**
 * Creates a `"private"` {@link KeyObject} from PEM, DER, or an existing private {@link KeyObject}.
 *
 * Supports RSA, EC, Ed25519, and X25519 private keys in PKCS#8, PKCS#1, or SEC1 formats.
 * Pass a {@link KeyObjectInput} with `{ key, format: "der", type: "pkcs8" }` for binary DER input.
 *
 * @param key - Private key input.
 * @returns A private {@link KeyObject} with `type === "private"`.
 * @throws {TypeError} If `key` is a `KeyObject` whose `type` is not `"private"`.
 * @throws {Error} If the key material cannot be parsed.
 * @example
 * ```ts
 * import { generateKeyPairPemSync, createPrivateKey } from "crypto";
 *
 * const { privateKey: pem } = generateKeyPairPemSync("ed25519");
 * const keyObj = createPrivateKey(pem);
 * console.log(keyObj.asymmetricKeyType); // "ed25519"
 * ```
 */
export function createPrivateKey(key: KeyInput): KeyObject {
  if (key instanceof KeyObject) {
    if (key.type !== "private") {
      throw new TypeError("KeyObject is not a private key");
    }
    return key;
  }
  const info = extractKeyInput(key);
  return makeKeyObjectFromBytes(info.bytes, true, info.format);
}

/**
 * Creates a `"public"` {@link KeyObject} from a public key or derives one from a private key.
 *
 * Passing a private key (PEM, DER, or private {@link KeyObject}) automatically derives its
 * corresponding SPKI public key.
 *
 * @param key - Public or private key input.
 * @returns A public {@link KeyObject} with `type === "public"`.
 * @throws {TypeError} If `key` is a `"secret"` `KeyObject`.
 * @throws {Error} If the key material cannot be parsed.
 * @example
 * ```ts
 * import { generateKeyPairSync, createPublicKey } from "crypto";
 *
 * const { privateKey } = generateKeyPairSync("ed25519");
 * const derivedPub = createPublicKey(privateKey);
 * console.log(derivedPub.type, derivedPub.asymmetricKeyType);
 * ```
 */
export function createPublicKey(key: KeyInput): KeyObject {
  if (key instanceof KeyObject) {
    if (key.type === "public") {
      return key;
    }
    if (key.type === "private") {
      const spkiPem = _crypto.derivePublicKey(key._bytes, key._format);
      return makeKeyObjectFromBytes(spkiPem, false, "pem");
    }
    throw new TypeError("Cannot derive public key from secret key");
  }
  const info = extractKeyInput(key);
  const spkiPem = _crypto.derivePublicKey(info.bytes, info.format);
  return makeKeyObjectFromBytes(spkiPem, false, "pem");
}

/**
 * Incremental cryptographic hash digest builder, created via {@link createHash}.
 */
export class Hash {
  _alg: string;
  _chunks: u8[];
  _finalized: boolean;
  _outputLength: number;

  /**
   * Creates a new `Hash` instance for `algorithm`.
   *
   * @param algorithm - Digest algorithm name (e.g. `"sha256"`, `"sha512"`, `"md5"`, `"blake2b512"`).
   * @param options - Optional XOF output length configuration.
   */
  constructor(algorithm: string, options?: HashOptions) {
    this._alg = algorithm;
    this._chunks = [];
    this._finalized = false;
    this._outputLength =
      options !== undefined && options.outputLength !== undefined
        ? f64(Math.trunc(options.outputLength))
        : -1;
  }

  /**
   * Appends data to the hash input buffer.
   *
   * @param data - Data chunk to hash.
   * @param inputEncoding - Optional encoding when `data` is a string (defaults to `"utf8"`).
   * @returns `this` for method chaining.
   * @throws {Error} If {@link digest} or {@link digestBuffer} has already been called.
   */
  update(data: BinaryLike, inputEncoding?: string): Hash {
    if (this._finalized) {
      throw new Error("Digest already called");
    }
    const bs = toBytes(data, inputEncoding);
    for (let i: number = 0; i < bs.length; i++) {
      this._chunks.push(bs[i]);
    }
    return this;
  }

  /**
   * Creates a deep copy of the current `Hash` state so it can be finalized independently
   * without finalizing the original instance.
   *
   * @param options - Optional override for `outputLength` (for XOF algorithms such as SHAKE).
   * @returns A new {@link Hash} containing the data accumulated so far.
   * @example
   * ```ts
   * import { createHash } from "crypto";
   *
   * const base = createHash("sha256").update("prefix:");
   * const h1 = base.copy().update("a").digest("hex");
   * const h2 = base.copy().update("b").digest("hex");
   * ```
   */
  copy(options?: HashOptions): Hash {
    const h = new Hash(this._alg, options);
    if (options === undefined || options.outputLength === undefined) {
      h._outputLength = this._outputLength;
    }
    for (let i: number = 0; i < this._chunks.length; i++) {
      h._chunks.push(this._chunks[i]);
    }
    return h;
  }

  /**
   * Finalizes the hash and returns the raw digest as a `Buffer`.
   *
   * @returns Digest bytes as a `Buffer`.
   * @throws {Error} If the hash has already been finalized.
   */
  digestBuffer(): Buffer {
    if (this._finalized) {
      throw new Error("Digest already called");
    }
    this._finalized = true;
    return new Buffer(_crypto.hash(this._alg, this._chunks, this._outputLength));
  }

  /**
   * Finalizes the hash and returns the digest as a `Buffer`.
   *
   * @returns Raw digest `Buffer`.
   * @throws {Error} If the hash has already been finalized.
   */
  digest(): Buffer;
  /**
   * Finalizes the hash and returns the digest encoded as a string (e.g. `"hex"` or `"base64"`).
   *
   * @param encoding - Output string encoding.
   * @returns Encoded digest string.
   * @throws {Error} If the hash has already been finalized.
   */
  digest(encoding: string): string;
  digest(encoding?: string): Buffer | string {
    const raw = this.digestBuffer();
    return encoding !== undefined ? raw.toString(encoding) : raw;
  }
}

/**
 * Incremental keyed-hash message authentication code (HMAC) builder, created via {@link createHmac}.
 */
export class Hmac {
  _alg: string;
  _key: u8[];
  _chunks: u8[];
  _finalized: boolean;

  /**
   * Creates a new `Hmac` instance.
   *
   * @param algorithm - Underlying hash algorithm (e.g. `"sha256"`).
   * @param key - Shared secret key bytes, string, or {@link KeyObject}.
   */
  constructor(algorithm: string, key: BinaryLike | KeyObject) {
    this._alg = algorithm;
    this._key = toBytes(key, "utf8");
    this._chunks = [];
    this._finalized = false;
  }

  /**
   * Appends data to the HMAC calculation.
   *
   * @param data - Data chunk to authenticate.
   * @param inputEncoding - Optional encoding when `data` is a string (defaults to `"utf8"`).
   * @returns `this` for method chaining.
   * @throws {Error} If {@link digest} or {@link digestBuffer} has already been called.
   */
  update(data: BinaryLike, inputEncoding?: string): Hmac {
    if (this._finalized) {
      throw new Error("Digest already called");
    }
    const bs = toBytes(data, inputEncoding);
    for (let i: number = 0; i < bs.length; i++) {
      this._chunks.push(bs[i]);
    }
    return this;
  }

  /**
   * Finalizes the HMAC and returns the raw MAC as a `Buffer`.
   *
   * @returns Raw HMAC `Buffer`.
   * @throws {Error} If already finalized.
   */
  digestBuffer(): Buffer {
    if (this._finalized) {
      throw new Error("Digest already called");
    }
    this._finalized = true;
    return new Buffer(_crypto.hmac(this._alg, this._key, this._chunks));
  }

  /**
   * Finalizes the HMAC and returns the MAC as a `Buffer`.
   *
   * @returns Raw HMAC `Buffer`.
   */
  digest(): Buffer;
  /**
   * Finalizes the HMAC and returns the MAC encoded as a string (e.g. `"hex"` or `"base64"`).
   *
   * @param encoding - Output string encoding.
   * @returns Encoded HMAC string.
   */
  digest(encoding: string): string;
  digest(encoding?: string): Buffer | string {
    const raw = this.digestBuffer();
    return encoding !== undefined ? raw.toString(encoding) : raw;
  }
}

/**
 * Symmetric cipher for encrypting data with an explicit initialization vector (IV),
 * created via {@link createCipheriv}.
 *
 * Supports block modes (e.g. `"aes-256-cbc"`, `"aes-128-ctr"`) and authenticated
 * encryption (AEAD) modes (e.g. `"aes-256-gcm"`, `"chacha20-poly1305"`). For AEAD modes,
 * optionally call {@link setAAD} before {@link final}, and retrieve the authentication tag
 * via {@link getAuthTag} **after** calling {@link final}.
 */
export class Cipheriv {
  _alg: string;
  _key: u8[];
  _iv: u8[];
  _aad: u8[];
  _buf: u8[];
  _tag: Buffer | null;
  _finalized: boolean;
  _autoPadding: boolean;
  _authTagLength: number;

  /**
   * Creates a new `Cipheriv` instance.
   *
   * @param algorithm - Cipher algorithm name (e.g. `"aes-256-gcm"`, `"aes-256-cbc"`, `"chacha20-poly1305"`).
   * @param key - Encryption key.
   * @param iv - Initialization vector / nonce, or `null` for modes that do not take an IV.
   * @param options - Optional AEAD configuration (`authTagLength`).
   */
  constructor(
    algorithm: string,
    key: BinaryLike | KeyObject,
    iv: BinaryLike | null,
    options?: CipherOptions
  ) {
    this._alg = algorithm;
    this._key = toBytes(key, "utf8");
    this._iv = toBytes(iv, "utf8");
    this._aad = [];
    this._buf = [];
    this._tag = null;
    this._finalized = false;
    this._autoPadding = true;
    this._authTagLength =
      options !== undefined && options.authTagLength !== undefined
        ? f64(Math.trunc(options.authTagLength))
        : 0;
  }

  /**
   * Enables or disables automatic PKCS#7 block padding (enabled by default).
   *
   * @param autoPadding - Pass `false` to disable automatic padding (defaults to `true`).
   * @returns `this` for method chaining.
   */
  setAutoPadding(autoPadding?: boolean): Cipheriv {
    this._autoPadding = autoPadding !== undefined ? autoPadding : true;
    return this;
  }

  /**
   * Supplies Additional Authenticated Data (AAD) for AEAD cipher modes (e.g. GCM, ChaCha20-Poly1305).
   *
   * AAD is authenticated by the resulting tag without being encrypted. Must be called
   * before {@link final}, and the exact same AAD bytes must be supplied to
   * {@link Decipheriv.setAAD} during decryption.
   *
   * @param buffer - Additional authenticated data.
   * @param _options - Optional AAD options (`plaintextLength` for CCM).
   * @returns `this` for method chaining.
   * @example
   * ```ts
   * import { createCipheriv, randomBytes } from "crypto";
   *
   * const cipher = createCipheriv("aes-256-gcm", randomBytes(32), randomBytes(12));
   * cipher.setAAD("header-metadata");
   * cipher.update("secret payload");
   * const ct = cipher.final();
   * const tag = cipher.getAuthTag();
   * ```
   */
  setAAD(buffer: BinaryLike, _options?: SetAADOptions): Cipheriv {
    const bs = toBytes(buffer, "utf8");
    for (let i: number = 0; i < bs.length; i++) {
      this._aad.push(bs[i]);
    }
    return this;
  }

  /**
   * Buffers plaintext data to be encrypted when {@link final} is called.
   *
   * @param data - Plaintext chunk.
   * @param inputEncoding - Optional character encoding when `data` is a string (defaults to `"utf8"`).
   * @returns Empty `Buffer` (full ciphertext is emitted by {@link final}).
   * @throws {Error} If the cipher has already been finalized.
   */
  update(data: BinaryLike, inputEncoding?: string): Buffer {
    if (this._finalized) {
      throw new Error("Cipher already finalized");
    }
    const bs = toBytes(data, inputEncoding);
    for (let i: number = 0; i < bs.length; i++) {
      this._buf.push(bs[i]);
    }
    return Buffer.alloc(0);
  }

  /**
   * Finalizes encryption of all buffered plaintext and returns the ciphertext `Buffer`.
   *
   * For AEAD modes, the authentication tag becomes available via {@link getAuthTag}.
   *
   * @returns Ciphertext `Buffer`.
   * @throws {Error} If the cipher has already been finalized or encryption fails.
   */
  final(): Buffer {
    if (this._finalized) {
      throw new Error("Cipher already finalized");
    }
    this._finalized = true;
    const packed = _crypto.cipherEncrypt(
      this._alg,
      this._key,
      this._iv,
      this._buf,
      this._aad,
      this._autoPadding,
      this._authTagLength
    );
    const tagLen = f64((packed[0]));
    if (tagLen > 0) {
      const t: u8[] = [];
      for (let i: number = 0; i < tagLen; i++) {
        t.push(packed[1 + i]);
      }
      this._tag = new Buffer(t);
    }
    const ct: u8[] = [];
    for (let i: number = 1 + tagLen; i < packed.length; i++) {
      ct.push(packed[i]);
    }
    return new Buffer(ct);
  }

  /**
   * Finalizes encryption and returns the ciphertext encoded with `outputEncoding` (e.g. `"hex"`, `"base64"`).
   *
   * @param outputEncoding - String encoding for the ciphertext.
   * @returns Encoded ciphertext string.
   */
  finalEncoded(outputEncoding: string): string {
    return this.final().toString(outputEncoding);
  }

  /**
   * Returns the AEAD authentication tag produced by {@link final}.
   *
   * Must be called **after** {@link final} on an AEAD cipher (such as `"aes-256-gcm"` or
   * `"chacha20-poly1305"`). Transmit or store this tag alongside the IV and ciphertext so
   * the decryptor can pass it to {@link Decipheriv.setAuthTag}.
   *
   * @returns Authentication tag `Buffer` (16 bytes by default for GCM / ChaCha20-Poly1305).
   * @throws {Error} If {@link final} has not yet been called or the cipher is not an AEAD mode.
   */
  getAuthTag(): Buffer {
    if (this._tag === null) {
      throw new Error("Auth tag not available (call final() first on AEAD cipher)");
    }
    return this._tag;
  }
}

/**
 * Symmetric decipher for decrypting data with an explicit initialization vector (IV),
 * created via {@link createDecipheriv}.
 */
export class Decipheriv {
  _alg: string;
  _key: u8[];
  _iv: u8[];
  _aad: u8[];
  _tag: u8[];
  _buf: u8[];
  _finalized: boolean;
  _autoPadding: boolean;

  /**
   * Creates a new `Decipheriv` instance.
   *
   * @param algorithm - Cipher algorithm name (must match the algorithm used for encryption).
   * @param key - Decryption key.
   * @param iv - Initialization vector / nonce, or `null`.
   * @param _options - Optional cipher configuration.
   */
  constructor(
    algorithm: string,
    key: BinaryLike | KeyObject,
    iv: BinaryLike | null,
    _options?: CipherOptions
  ) {
    this._alg = algorithm;
    this._key = toBytes(key, "utf8");
    this._iv = toBytes(iv, "utf8");
    this._aad = [];
    this._tag = [];
    this._buf = [];
    this._finalized = false;
    this._autoPadding = true;
  }

  /**
   * Enables or disables automatic PKCS#7 unpadding (enabled by default).
   *
   * @param autoPadding - Pass `false` to disable automatic unpadding (defaults to `true`).
   * @returns `this` for method chaining.
   */
  setAutoPadding(autoPadding?: boolean): Decipheriv {
    this._autoPadding = autoPadding !== undefined ? autoPadding : true;
    return this;
  }

  /**
   * Supplies Additional Authenticated Data (AAD) for AEAD cipher modes.
   *
   * Must match the exact AAD bytes passed to {@link Cipheriv.setAAD} during encryption,
   * otherwise {@link final} will throw an authentication failure error.
   *
   * @param buffer - Additional authenticated data matching what was used during encryption.
   * @param _options - Optional AAD options.
   * @returns `this` for method chaining.
   */
  setAAD(buffer: BinaryLike, _options?: SetAADOptions): Decipheriv {
    const bs = toBytes(buffer, "utf8");
    for (let i: number = 0; i < bs.length; i++) {
      this._aad.push(bs[i]);
    }
    return this;
  }

  /**
   * Sets the expected AEAD authentication tag prior to calling {@link final}.
   *
   * Required for AEAD decryption modes (e.g. `"aes-256-gcm"`, `"chacha20-poly1305"`).
   * If the tag does not match the ciphertext, IV, or AAD, {@link final} throws an error.
   *
   * @param tag - Authentication tag produced by {@link Cipheriv.getAuthTag}.
   * @returns `this` for method chaining.
   */
  setAuthTag(tag: Buffer): Decipheriv {
    this._tag = tag.toBytes();
    return this;
  }

  /**
   * Buffers ciphertext data to be decrypted when {@link final} is called.
   *
   * @param data - Ciphertext chunk.
   * @param inputEncoding - Optional encoding when `data` is a string (e.g. `"hex"` or `"base64"`).
   * @returns Empty `Buffer` (full plaintext is emitted by {@link final}).
   * @throws {Error} If the decipher has already been finalized.
   */
  update(data: BinaryLike, inputEncoding?: string): Buffer {
    if (this._finalized) {
      throw new Error("Decipher already finalized");
    }
    const bs = toBytes(data, inputEncoding);
    for (let i: number = 0; i < bs.length; i++) {
      this._buf.push(bs[i]);
    }
    return Buffer.alloc(0);
  }

  /**
   * Finalizes decryption and authentication of all buffered ciphertext.
   *
   * @returns Decrypted plaintext `Buffer`.
   * @throws {Error} If already finalized, padding is invalid, or AEAD tag verification fails.
   */
  final(): Buffer {
    if (this._finalized) {
      throw new Error("Decipher already finalized");
    }
    this._finalized = true;
    return new Buffer(
      _crypto.cipherDecrypt(
        this._alg,
        this._key,
        this._iv,
        this._buf,
        this._aad,
        this._tag,
        this._autoPadding
      )
    );
  }

  /**
   * Finalizes decryption and decodes the plaintext using `outputEncoding` (e.g. `"utf8"`).
   *
   * @param outputEncoding - Character encoding for the resulting plaintext string.
   * @returns Decoded plaintext string.
   */
  finalEncoded(outputEncoding: string): string {
    return this.final().toString(outputEncoding);
  }
}

/**
 * Incremental digital signature generator, created via {@link createSign}.
 */
export class Sign {
  _alg: string;
  _buf: u8[];

  /**
   * Creates a new `Sign` instance for the specified digest algorithm.
   *
   * @param algorithm - Digest algorithm name (e.g. `"SHA256"`, `"SHA384"`).
   */
  constructor(algorithm: string) {
    this._alg = algorithm;
    this._buf = [];
  }

  /**
   * Appends data to be signed.
   *
   * @param data - Message chunk to sign.
   * @param inputEncoding - Optional encoding when `data` is a string (defaults to `"utf8"`).
   * @returns `this` for method chaining.
   */
  update(data: BinaryLike, inputEncoding?: string): Sign {
    const bs = toBytes(data, inputEncoding);
    for (let i: number = 0; i < bs.length; i++) {
      this._buf.push(bs[i]);
    }
    return this;
  }

  /**
   * Calculates the digital signature using `privateKey` and returns it as a `Buffer`.
   *
   * @param privateKey - Private key (PEM/DER, `KeyObject`, or {@link KeyObjectInput} with padding/salt options).
   * @returns Signature `Buffer`.
   */
  sign(privateKey: KeyInput): Buffer;
  /**
   * Calculates the digital signature using `privateKey` and returns it as an encoded string.
   *
   * @param privateKey - Private key.
   * @param outputEncoding - Output string encoding (e.g. `"base64"`, `"hex"`).
   * @returns Encoded signature string.
   */
  sign(privateKey: KeyInput, outputEncoding: string): string;
  sign(privateKey: KeyInput, outputEncoding?: string): Buffer | string {
    const k = extractKeyInput(privateKey);
    const sig = new Buffer(
      _crypto.signData(
        this._alg,
        this._buf,
        k.bytes,
        k.format,
        k.padding,
        k.saltLength,
        k.dsaEncoding
      )
    );
    return outputEncoding !== undefined ? sig.toString(outputEncoding) : sig;
  }
}

/**
 * Incremental digital signature verifier, created via {@link createVerify}.
 */
export class Verify {
  _alg: string;
  _buf: u8[];

  /**
   * Creates a new `Verify` instance for the specified digest algorithm.
   *
   * @param algorithm - Digest algorithm name (e.g. `"SHA256"`).
   */
  constructor(algorithm: string) {
    this._alg = algorithm;
    this._buf = [];
  }

  /**
   * Appends message data to be verified.
   *
   * @param data - Message chunk.
   * @param inputEncoding - Optional encoding when `data` is a string (defaults to `"utf8"`).
   * @returns `this` for method chaining.
   */
  update(data: BinaryLike, inputEncoding?: string): Verify {
    const bs = toBytes(data, inputEncoding);
    for (let i: number = 0; i < bs.length; i++) {
      this._buf.push(bs[i]);
    }
    return this;
  }

  /**
   * Verifies `signature` against the accumulated data using `publicKey`.
   *
   * @param publicKey - Public key (or private key from which it can be derived).
   * @param signature - Signature bytes or encoded string.
   * @param signatureEncoding - Encoding of `signature` if provided as a string (e.g. `"hex"`, `"base64"`).
   * @returns `true` if the signature is valid, otherwise `false`.
   */
  verify(publicKey: KeyInput, signature: BinaryLike, signatureEncoding?: string): boolean {
    const k = extractKeyInput(publicKey);
    const sigBytes = toBytes(signature, signatureEncoding);
    return _crypto.verifyData(
      this._alg,
      this._buf,
      k.bytes,
      k.format,
      sigBytes,
      k.padding,
      k.saltLength,
      k.dsaEncoding
    );
  }
}

/**
 * Elliptic Curve Diffie-Hellman (ECDH) key exchange utility, created via {@link createECDH}.
 */
export class ECDH {
  _id: number;

  /**
   * Initializes an ECDH context for the named elliptic curve.
   *
   * @param curveName - Curve name (e.g. `"prime256v1"`, `"secp384r1"`, `"secp256k1"`).
   */
  constructor(curveName: string) {
    this._id = _crypto.ecdhCreate(curveName);
  }

  /**
   * Generates a new private and public EC key pair and returns the public key as a `Buffer`.
   *
   * @returns Public key bytes as a `Buffer`.
   */
  generateKeys(): Buffer;
  /**
   * Generates a new private and public EC key pair and returns the public key as an encoded string.
   *
   * @param encoding - Output string encoding (e.g. `"hex"`, `"base64"`).
   * @param format - Point format (`"uncompressed"` or `"compressed"`).
   * @returns Encoded public key string.
   */
  generateKeys(encoding: string, format?: string): string;
  generateKeys(encoding?: string, format?: string): Buffer | string {
    const compressed = format === "compressed";
    const buf = new Buffer(_crypto.ecdhGenerateKeys(this._id, compressed));
    return encoding !== undefined ? buf.toString(encoding) : buf;
  }

  /**
   * Returns the ECDH public key as a `Buffer`.
   *
   * @returns Public key `Buffer`.
   */
  getPublicKey(): Buffer;
  /**
   * Returns the ECDH public key as an encoded string.
   *
   * @param encoding - Output string encoding (e.g. `"hex"`, `"base64"`).
   * @param format - Point format (`"uncompressed"` or `"compressed"`).
   * @returns Encoded public key string.
   */
  getPublicKey(encoding: string, format?: string): string;
  getPublicKey(encoding?: string, format?: string): Buffer | string {
    const compressed = format === "compressed";
    const buf = new Buffer(_crypto.ecdhGetPublicKey(this._id, compressed));
    return encoding !== undefined ? buf.toString(encoding) : buf;
  }

  /**
   * Returns the ECDH private key as a `Buffer`.
   *
   * @returns Private key `Buffer`.
   */
  getPrivateKey(): Buffer;
  /**
   * Returns the ECDH private key as an encoded string.
   *
   * @param encoding - Output string encoding (e.g. `"hex"`, `"base64"`).
   * @returns Encoded private key string.
   */
  getPrivateKey(encoding: string): string;
  getPrivateKey(encoding?: string): Buffer | string {
    const buf = new Buffer(_crypto.ecdhGetPrivateKey(this._id));
    return encoding !== undefined ? buf.toString(encoding) : buf;
  }

  /**
   * Sets the ECDH private key and recomputes the corresponding public key.
   *
   * @param privateKey - Private key bytes or encoded string.
   * @param encoding - Optional encoding when `privateKey` is a string.
   */
  setPrivateKey(privateKey: BinaryLike, encoding?: string): void {
    _crypto.ecdhSetPrivateKey(this._id, toBytes(privateKey, encoding));
  }

  /**
   * Computes the shared ECDH secret with `otherPublicKey` and returns it as a `Buffer`.
   *
   * @param otherPublicKey - Peer's public key.
   * @param inputEncoding - Optional encoding when `otherPublicKey` is a string.
   * @returns Shared secret `Buffer`.
   */
  computeSecret(otherPublicKey: BinaryLike, inputEncoding?: string): Buffer;
  /**
   * Computes the shared ECDH secret with `otherPublicKey` and returns it as an encoded string.
   *
   * @param otherPublicKey - Peer's public key.
   * @param inputEncoding - Optional encoding when `otherPublicKey` is a string.
   * @param outputEncoding - Output encoding for the shared secret (e.g. `"hex"`, `"base64"`).
   * @returns Encoded shared secret string.
   */
  computeSecret(
    otherPublicKey: BinaryLike,
    inputEncoding: string | undefined,
    outputEncoding: string
  ): string;
  computeSecret(
    otherPublicKey: BinaryLike,
    inputEncoding?: string,
    outputEncoding?: string
  ): Buffer | string {
    const secret = new Buffer(
      _crypto.ecdhComputeSecret(this._id, toBytes(otherPublicKey, inputEncoding))
    );
    return outputEncoding !== undefined ? secret.toString(outputEncoding) : secret;
  }
}

/**
 * Creates and returns a {@link Hash} object for generating cryptographic digests incrementally.
 *
 * Call {@link Hash.update} one or more times with string or `Buffer` chunks, then finalize
 * with {@link Hash.digest} (or {@link Hash.digestBuffer}). For extendable-output functions
 * (XOFs) such as `"shake128"` or `"shake256"`, specify `options.outputLength` in bytes.
 *
 * @param algorithm - Hash algorithm name (e.g. `"sha256"`, `"sha512"`, `"sha3-256"`, `"blake2b512"`; see {@link getHashes}).
 * @param options - Optional XOF output length configuration (`{ outputLength }`).
 * @returns A new {@link Hash} instance.
 * @throws {Error} On {@link Hash.digest} if `algorithm` is unsupported.
 * @example
 * ```ts
 * import { createHash } from "crypto";
 *
 * const hex = createHash("sha256")
 *   .update("hello ")
 *   .update("world")
 *   .digest("hex");
 * console.log(hex);
 * ```
 */
export function createHash(algorithm: string, options?: HashOptions): Hash {
  return new Hash(algorithm, options);
}

/**
 * Creates and returns an {@link Hmac} object using the given `algorithm` and shared `key`.
 *
 * Call {@link Hmac.update} with message data and finalize with {@link Hmac.digest}.
 * Always compare MAC digests with {@link timingSafeEqual} to avoid timing side-channel leaks.
 *
 * @param algorithm - Underlying hash algorithm name (e.g. `"sha256"`, `"sha512"`).
 * @param key - Shared secret key as a `string` (UTF-8), `Buffer`, or {@link KeyObject}.
 * @returns A new {@link Hmac} instance.
 * @example
 * ```ts
 * import { createHmac } from "crypto";
 *
 * const mac = createHmac("sha256", "shared-secret")
 *   .update("important message")
 *   .digest("hex");
 * console.log(mac);
 * ```
 */
export function createHmac(algorithm: string, key: BinaryLike | KeyObject): Hmac {
  return new Hmac(algorithm, key);
}

/**
 * One-shot helper that computes the raw cryptographic digest of `data` as a `Buffer`.
 *
 * @param algorithm - Hash algorithm name (e.g. `"sha256"`).
 * @param data - Input string (UTF-8) or `Buffer`.
 * @returns Raw digest `Buffer`.
 */
export function hashBuffer(algorithm: string, data: BinaryLike): Buffer {
  return new Buffer(_crypto.hash(algorithm, toBytes(data, "utf8"), -1));
}

/**
 * One-shot helper that computes the cryptographic digest of `data` as an encoded string.
 *
 * Faster and more concise than {@link createHash} when the entire input is already in memory.
 * Defaults to `"hex"` output encoding when `outputEncoding` is omitted.
 *
 * @param algorithm - Hash algorithm name (e.g. `"sha256"`, `"sha512"`, `"md5"`).
 * @param data - Input string (UTF-8) or `Buffer`.
 * @param outputEncoding - Output string encoding (`"hex"`, `"base64"`, `"base64url"`; defaults to `"hex"`).
 * @returns Encoded digest string.
 * @throws {Error} If `algorithm` is unsupported.
 * @example
 * ```ts
 * import { hash } from "crypto";
 *
 * const sha256Hex = hash("sha256", "hello world");
 * const sha256B64 = hash("sha256", "hello world", "base64");
 * ```
 */
export function hash(algorithm: string, data: BinaryLike, outputEncoding?: string): string {
  const enc = outputEncoding !== undefined ? outputEncoding : "hex";
  return hashBuffer(algorithm, data).toString(enc);
}

/**
 * Creates and returns a {@link Cipheriv} object for symmetric encryption with an explicit IV/nonce.
 *
 * Prefer authenticated encryption (AEAD) modes such as `"aes-256-gcm"` (32-byte key, 12-byte
 * unique nonce) or `"chacha20-poly1305"` over unauthenticated modes like CBC. Never reuse a
 * `(key, iv)` pair. For AEAD modes, call {@link Cipheriv.setAAD} before {@link Cipheriv.final}
 * and retrieve the authentication tag with {@link Cipheriv.getAuthTag} after {@link Cipheriv.final}.
 *
 * @param algorithm - Cipher algorithm name (e.g. `"aes-256-gcm"`, `"aes-256-cbc"`, `"chacha20-poly1305"`; see {@link getCiphers}).
 * @param key - Encryption key matching the algorithm's required length (e.g. 32 bytes for AES-256).
 * @param iv - Cryptographically random initialization vector / nonce, or `null` for ECB mode.
 * @param options - Optional AEAD options (`{ authTagLength }`).
 * @returns A new {@link Cipheriv} instance.
 * @throws {Error} On {@link Cipheriv.final} if the algorithm, key length, or IV length is invalid.
 * @example
 * ```ts
 * import { createCipheriv, createDecipheriv, randomBytes } from "crypto";
 *
 * const key = randomBytes(32);
 * const iv = randomBytes(12);
 * const aad = "context-header";
 *
 * const cipher = createCipheriv("aes-256-gcm", key, iv);
 * cipher.setAAD(aad);
 * cipher.update("confidential message", "utf8");
 * const ciphertext = cipher.final();
 * const authTag = cipher.getAuthTag();
 *
 * const decipher = createDecipheriv("aes-256-gcm", key, iv);
 * decipher.setAAD(aad);
 * decipher.setAuthTag(authTag);
 * decipher.update(ciphertext);
 * const plaintext = decipher.finalEncoded("utf8");
 * console.log(plaintext); // "confidential message"
 * ```
 */
export function createCipheriv(
  algorithm: string,
  key: BinaryLike | KeyObject,
  iv: BinaryLike | null,
  options?: CipherOptions
): Cipheriv {
  return new Cipheriv(algorithm, key, iv, options);
}

/**
 * Creates and returns a {@link Decipheriv} object for symmetric decryption with an explicit IV/nonce.
 *
 * For AEAD modes (e.g. `"aes-256-gcm"`, `"chacha20-poly1305"`), you **must** supply the
 * expected authentication tag via {@link Decipheriv.setAuthTag} (and matching AAD via
 * {@link Decipheriv.setAAD}, if used) before calling {@link Decipheriv.final}. If
 * authentication fails or the ciphertext was tampered with, `final()` throws an error.
 *
 * @param algorithm - Cipher algorithm name matching the encryption algorithm (see {@link getCiphers}).
 * @param key - Decryption key matching the encryption key.
 * @param iv - Initialization vector / nonce matching encryption, or `null`.
 * @param options - Optional cipher options (`{ authTagLength }`).
 * @returns A new {@link Decipheriv} instance.
 * @throws {Error} On {@link Decipheriv.final} if authentication fails, padding is invalid, or key/IV length is wrong.
 * @example
 * ```ts
 * import { createCipheriv, createDecipheriv, randomBytes } from "crypto";
 *
 * const key = randomBytes(32);
 * const iv = randomBytes(16);
 * const enc = createCipheriv("aes-256-cbc", key, iv);
 * enc.update("hello world", "utf8");
 * const ct = enc.final();
 *
 * const dec = createDecipheriv("aes-256-cbc", key, iv);
 * dec.update(ct);
 * console.log(dec.finalEncoded("utf8")); // "hello world"
 * ```
 */
export function createDecipheriv(
  algorithm: string,
  key: BinaryLike | KeyObject,
  iv: BinaryLike | null,
  options?: CipherOptions
): Decipheriv {
  return new Decipheriv(algorithm, key, iv, options);
}

/**
 * Creates and returns a {@link Sign} object for incremental digital signing.
 *
 * Feed message chunks via {@link Sign.update}, then call {@link Sign.sign} with a private
 * key (PEM/DER, {@link KeyObject}, or {@link KeyObjectInput} for RSA-PSS or IEEE P1363 ECDSA).
 * For one-shot signing (including Ed25519), see {@link sign}.
 *
 * @param algorithm - Digest algorithm name (e.g. `"SHA256"`, `"SHA384"`, `"SHA512"`).
 * @returns A new {@link Sign} instance.
 * @example
 * ```ts
 * import { generateKeyPairSync, createSign, createVerify } from "crypto";
 *
 * const { publicKey, privateKey } = generateKeyPairSync("ec", {
 *   namedCurve: "prime256v1",
 * });
 * const signer = createSign("SHA256");
 * signer.update("hello world");
 * const sig = signer.sign(privateKey, "base64");
 *
 * const verifier = createVerify("SHA256");
 * verifier.update("hello world");
 * console.log(verifier.verify(publicKey, sig, "base64")); // true
 * ```
 */
export function createSign(algorithm: string): Sign {
  return new Sign(algorithm);
}

/**
 * Creates and returns a {@link Verify} object for incremental digital signature verification.
 *
 * Feed the original message via {@link Verify.update}, then call {@link Verify.verify} with
 * the signer's public key and signature.
 *
 * @param algorithm - Digest algorithm name matching the one used to sign (e.g. `"SHA256"`).
 * @returns A new {@link Verify} instance.
 * @example
 * ```ts
 * import { generateKeyPairSync, createSign, createVerify } from "crypto";
 *
 * const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
 * const sig = createSign("SHA256").update("payload").sign(privateKey);
 * const ok = createVerify("SHA256").update("payload").verify(publicKey, sig);
 * console.log(ok); // true
 * ```
 */
export function createVerify(algorithm: string): Verify {
  return new Verify(algorithm);
}

/**
 * One-shot digital signature calculation over `data` using `key`.
 *
 * Pass `null` or `undefined` for `algorithm` when signing with Ed25519 keys, or a digest
 * name (e.g. `"sha256"`) for RSA and ECDSA keys. Pass a {@link KeyObjectInput} object to
 * customize RSA-PSS (`padding: constants.RSA_PKCS1_PSS_PADDING`, `saltLength`) or ECDSA
 * encoding (`dsaEncoding: "ieee-p1363"`).
 *
 * @param algorithm - Digest algorithm name (e.g. `"sha256"`), or `null`/`undefined` for Ed25519.
 * @param data - Message bytes or UTF-8 string to sign.
 * @param key - Private key (PEM/DER, {@link KeyObject}, or {@link KeyObjectInput}).
 * @returns Raw signature `Buffer`.
 * @throws {Error} If the key or algorithm is invalid.
 * @example
 * ```ts
 * import { generateKeyPairSync, sign, verify } from "crypto";
 *
 * const { publicKey, privateKey } = generateKeyPairSync("ed25519");
 * const signature = sign(null, "hello ed25519", privateKey);
 * console.log(verify(null, "hello ed25519", publicKey, signature)); // true
 * ```
 */
export function sign(algorithm: string | null | undefined, data: BinaryLike, key: KeyInput): Buffer {
  const k = extractKeyInput(key);
  const alg = algorithm !== null && algorithm !== undefined ? algorithm : "";
  return new Buffer(
    _crypto.signData(
      alg,
      toBytes(data, "utf8"),
      k.bytes,
      k.format,
      k.padding,
      k.saltLength,
      k.dsaEncoding
    )
  );
}

/**
 * One-shot digital signature verification over `data` using `key` and `signature`.
 *
 * Pass `null` or `undefined` for `algorithm` when verifying Ed25519 signatures, and match
 * any RSA-PSS or ECDSA `dsaEncoding` options passed to {@link sign}.
 *
 * @param algorithm - Digest algorithm name, or `null`/`undefined` for Ed25519.
 * @param data - Original message bytes or UTF-8 string.
 * @param key - Public key (or private key, or {@link KeyObjectInput}).
 * @param signature - Raw signature bytes to verify.
 * @returns `true` if the signature is valid for `data` and `key`, otherwise `false`.
 * @example
 * ```ts
 * import { generateKeyPairSync, sign, verify, constants } from "crypto";
 *
 * const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
 * const sig = sign("sha256", "document", {
 *   key: privateKey,
 *   padding: constants.RSA_PKCS1_PSS_PADDING,
 *   saltLength: constants.RSA_PSS_SALTLEN_DIGEST,
 * });
 * const valid = verify("sha256", "document", {
 *   key: publicKey,
 *   padding: constants.RSA_PKCS1_PSS_PADDING,
 *   saltLength: constants.RSA_PSS_SALTLEN_DIGEST,
 * }, sig);
 * console.log(valid); // true
 * ```
 */
export function verify(
  algorithm: string | null | undefined,
  data: BinaryLike,
  key: KeyInput,
  signature: BinaryLike
): boolean {
  const k = extractKeyInput(key);
  const alg = algorithm !== null && algorithm !== undefined ? algorithm : "";
  return _crypto.verifyData(
    alg,
    toBytes(data, "utf8"),
    k.bytes,
    k.format,
    toBytes(signature, "utf8"),
    k.padding,
    k.saltLength,
    k.dsaEncoding
  );
}

/**
 * Encrypts `buffer` with an RSA public key.
 *
 * Defaults to OAEP padding (`constants.RSA_PKCS1_OAEP_PADDING`) with `oaepHash: "sha1"`.
 * Pass a {@link KeyObjectInput} object to specify `{ padding, oaepHash: "sha256", oaepLabel }`.
 * RSA encryption is limited by key size minus padding overhead; for large payloads, encrypt
 * a random symmetric key with RSA and encrypt the payload with AES-GCM.
 *
 * @param key - Public key (or {@link KeyObjectInput} specifying `padding`, `oaepHash`, `oaepLabel`).
 * @param buffer - Plaintext data (`Buffer` or UTF-8 string) to encrypt.
 * @returns Ciphertext `Buffer`.
 * @throws {Error} If the key is not an RSA key or the plaintext exceeds the padded block limit.
 * @example
 * ```ts
 * import { generateKeyPairSync, publicEncrypt, privateDecrypt, constants } from "crypto";
 *
 * const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
 * const encrypted = publicEncrypt(
 *   { key: publicKey, padding: constants.RSA_PKCS1_OAEP_PADDING, oaepHash: "sha256" },
 *   "secret key material"
 * );
 * const decrypted = privateDecrypt(
 *   { key: privateKey, padding: constants.RSA_PKCS1_OAEP_PADDING, oaepHash: "sha256" },
 *   encrypted
 * );
 * console.log(decrypted.toString("utf8")); // "secret key material"
 * ```
 */
export function publicEncrypt(key: KeyInput, buffer: BinaryLike): Buffer {
  const k = extractKeyInput(key);
  const pad = k.padding === 0 ? constants.RSA_PKCS1_OAEP_PADDING : f64(k.padding);
  return new Buffer(
    _crypto.publicEncrypt(
      k.bytes,
      k.format,
      toBytes(buffer, "utf8"),
      f64(Math.trunc(pad)),
      k.oaepHash,
      k.oaepLabel
    )
  );
}

/**
 * Decrypts `buffer` previously encrypted with {@link publicEncrypt} using an RSA private key.
 *
 * The `padding`, `oaepHash`, and `oaepLabel` options (defaults: OAEP with `"sha1"`) must
 * match those used during {@link publicEncrypt}.
 *
 * @param key - Private key (or {@link KeyObjectInput} matching the encryption padding/OAEP options).
 * @param buffer - Ciphertext `Buffer` to decrypt.
 * @returns Decrypted plaintext `Buffer`.
 * @throws {Error} If decryption or padding verification fails.
 * @example
 * ```ts
 * import { generateKeyPairSync, publicEncrypt, privateDecrypt } from "crypto";
 *
 * const { publicKey, privateKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
 * const ct = publicEncrypt(publicKey, "top secret");
 * console.log(privateDecrypt(privateKey, ct).toString("utf8")); // "top secret"
 * ```
 */
export function privateDecrypt(key: KeyInput, buffer: BinaryLike): Buffer {
  const k = extractKeyInput(key);
  const pad = k.padding === 0 ? constants.RSA_PKCS1_OAEP_PADDING : f64(k.padding);
  return new Buffer(
    _crypto.privateDecrypt(
      k.bytes,
      k.format,
      toBytes(buffer, "utf8"),
      f64(Math.trunc(pad)),
      k.oaepHash,
      k.oaepLabel
    )
  );
}

/**
 * Creates an {@link ECDH} key exchange instance for `curveName`.
 *
 * Both parties generate keys on the same curve, exchange public keys, and call
 * {@link ECDH.computeSecret} to derive an identical shared secret. Pass the raw shared
 * secret through a KDF such as {@link hkdfSync} before using it as a symmetric encryption key.
 *
 * @param curveName - Named elliptic curve (e.g. `"prime256v1"`, `"secp384r1"`, `"secp256k1"`; see {@link getCurves}).
 * @returns A new {@link ECDH} instance.
 * @throws {Error} If `curveName` is not supported.
 * @example
 * ```ts
 * import { createECDH } from "crypto";
 *
 * const alice = createECDH("prime256v1");
 * const bob = createECDH("prime256v1");
 * const alicePub = alice.generateKeys();
 * const bobPub = bob.generateKeys();
 *
 * const aliceSecret = alice.computeSecret(bobPub);
 * const bobSecret = bob.computeSecret(alicePub);
 * console.log(aliceSecret.equals(bobSecret)); // true
 * ```
 */
export function createECDH(curveName: string): ECDH {
  return new ECDH(curveName);
}

/**
 * Computes a Diffie-Hellman / X25519 / ECDH shared secret from a local private key and peer public key.
 *
 * Works with `KeyObject`s (or PEM/DER keys) generated by {@link generateKeyPairSync} for
 * `"x25519"` or `"ec"` curves. Derive final session keys from the returned secret using
 * {@link hkdfSync} or {@link hkdf}.
 *
 * @param options - Object containing `privateKey` (local) and `publicKey` (peer).
 * @returns Raw shared secret `Buffer`.
 * @throws {Error} If the keys have mismatched algorithms/curves or are invalid.
 * @example
 * ```ts
 * import { generateKeyPairSync, diffieHellman } from "crypto";
 *
 * const alice = generateKeyPairSync("x25519");
 * const bob = generateKeyPairSync("x25519");
 *
 * const s1 = diffieHellman({ privateKey: alice.privateKey, publicKey: bob.publicKey });
 * const s2 = diffieHellman({ privateKey: bob.privateKey, publicKey: alice.publicKey });
 * console.log(s1.equals(s2)); // true
 * ```
 */
export function diffieHellman(options: DiffieHellmanOptions): Buffer {
  const privK = extractKeyInput(options.privateKey);
  const pubK = extractKeyInput(options.publicKey);
  return new Buffer(
    _crypto.diffieHellman(privK.bytes, privK.format, pubK.bytes, pubK.format)
  );
}

function splitPackedKeyPair(packed: u8[]): { pubBytes: u8[]; privBytes: u8[] } {
  const pubLen =
    f64((packed[0])) |
    (f64((packed[1])) << 8) |
    (f64((packed[2])) << 16) |
    (f64((packed[3])) << 24);
  const pubBytes: u8[] = [];
  for (let i: number = 0; i < pubLen; i++) {
    pubBytes.push(packed[4 + i]);
  }
  const privBytes: u8[] = [];
  for (let i: number = 4 + pubLen; i < packed.length; i++) {
    privBytes.push(packed[i]);
  }
  return { pubBytes, privBytes };
}

function unpackKeyPairObjects(packed: u8[]): KeyPairResult {
  const parts = splitPackedKeyPair(packed);
  return {
    publicKey: makeKeyObjectFromBytes(parts.pubBytes, false, "pem"),
    privateKey: makeKeyObjectFromBytes(parts.privBytes, true, "pem"),
  };
}

/**
 * Synchronously generates an asymmetric key pair of the specified `type`.
 *
 * Supported key types include `"rsa"` (defaults to `modulusLength: 2048`), `"ec"`
 * (specify `namedCurve`, e.g. `"prime256v1"` or `"secp384r1"`), `"ed25519"`, and `"x25519"`.
 * For expensive RSA key generation on an event loop, prefer async {@link generateKeyPair}.
 *
 * @param type - Key type (`"rsa"`, `"ec"`, `"ed25519"`, or `"x25519"`).
 * @param options - Algorithm-specific options (`modulusLength`, `namedCurve`, key encodings).
 * @returns A {@link KeyPairResult} containing `publicKey` and `privateKey` {@link KeyObject}s.
 * @throws {Error} If `type` or the provided curve/modulus options are unsupported.
 * @example
 * ```ts
 * import { generateKeyPairSync } from "crypto";
 *
 * const ed = generateKeyPairSync("ed25519");
 * const ec = generateKeyPairSync("ec", { namedCurve: "prime256v1" });
 * const rsa = generateKeyPairSync("rsa", { modulusLength: 2048 });
 * ```
 */
export function generateKeyPairSync(type: string, options?: KeyPairOptions): KeyPairResult {
  let modLen: number = 2048;
  let curve = "";
  let pubType = "spki";
  let privType = "pkcs8";

  if (options !== undefined) {
    if (options.modulusLength !== undefined) modLen = f64(Math.trunc(options.modulusLength));
    if (options.namedCurve !== undefined) curve = options.namedCurve;
    if (options.publicKeyEncoding !== undefined) {
      const pubEnc = options.publicKeyEncoding;
      if (pubEnc.type !== undefined) pubType = pubEnc.type;
    }
    if (options.privateKeyEncoding !== undefined) {
      const privEnc = options.privateKeyEncoding;
      if (privEnc.type !== undefined) privType = privEnc.type;
    }
  }

  const packed = _crypto.generateKeyPairSync(
    type,
    modLen,
    curve,
    pubType,
    "pem",
    privType,
    "pem"
  );
  return unpackKeyPairObjects(packed);
}

/**
 * Synchronously generates an asymmetric key pair and returns both keys as PEM strings.
 *
 * Defaults to `"spki"` for `publicKey` and `"pkcs8"` for `privateKey`.
 *
 * @param type - Key type (e.g. `"rsa"`, `"ec"`, `"ed25519"`, `"x25519"`).
 * @param options - Algorithm-specific options and PEM encoding types.
 * @returns A {@link PemKeyPairResult} containing PEM-encoded `publicKey` and `privateKey` strings.
 * @throws {Error} If `type` or options are unsupported.
 * @example
 * ```ts
 * import { generateKeyPairPemSync } from "crypto";
 *
 * const { publicKey, privateKey } = generateKeyPairPemSync("ed25519");
 * console.log(publicKey.startsWith("-----BEGIN PUBLIC KEY-----"));
 * ```
 */
export function generateKeyPairPemSync(type: string, options?: KeyPairOptions): PemKeyPairResult {
  const kp = generateKeyPairSync(type, options);
  let pubType = "spki";
  let privType = "pkcs8";
  if (options !== undefined) {
    if (options.publicKeyEncoding !== undefined) {
      const pubEnc = options.publicKeyEncoding;
      if (pubEnc.type !== undefined) pubType = pubEnc.type;
    }
    if (options.privateKeyEncoding !== undefined) {
      const privEnc = options.privateKeyEncoding;
      if (privEnc.type !== undefined) privType = privEnc.type;
    }
  }
  return {
    publicKey: kp.publicKey.exportPem(pubType),
    privateKey: kp.privateKey.exportPem(privType),
  };
}

/**
 * Asynchronously generates an asymmetric key pair of the specified `type` without blocking
 * the main thread.
 *
 * Recommended over {@link generateKeyPairSync} for RSA key generation.
 *
 * @param type - Key type (`"rsa"`, `"ec"`, `"ed25519"`, or `"x25519"`).
 * @param options - Algorithm-specific options (`modulusLength`, `namedCurve`, key encodings).
 * @returns A promise resolving to a {@link KeyPairResult} with `publicKey` and `privateKey` {@link KeyObject}s.
 * @throws {Error} Rejects if `type` or options are unsupported.
 * @example
 * ```ts
 * import { generateKeyPair } from "crypto";
 *
 * const { publicKey, privateKey } = await generateKeyPair("rsa", {
 *   modulusLength: 2048,
 * });
 * console.log(publicKey.asymmetricKeyDetails?.modulusLength); // 2048
 * ```
 */
export async function generateKeyPair(
  type: string,
  options?: KeyPairOptions
): Promise<KeyPairResult> {
  let modLen: number = 2048;
  let curve = "";
  let pubType = "spki";
  let privType = "pkcs8";

  if (options !== undefined) {
    if (options.modulusLength !== undefined) modLen = f64(Math.trunc(options.modulusLength));
    if (options.namedCurve !== undefined) curve = options.namedCurve;
    if (options.publicKeyEncoding !== undefined) {
      const pubEnc = options.publicKeyEncoding;
      if (pubEnc.type !== undefined) pubType = pubEnc.type;
    }
    if (options.privateKeyEncoding !== undefined) {
      const privEnc = options.privateKeyEncoding;
      if (privEnc.type !== undefined) privType = privEnc.type;
    }
  }

  const packed = await _crypto.generateKeyPairAsync(
    type,
    modLen,
    curve,
    pubType,
    "pem",
    privType,
    "pem"
  );
  return unpackKeyPairObjects(packed);
}

/**
 * Synchronously generates a cryptographically random symmetric secret key.
 *
 * For `"aes"`, `options.length` must be `128`, `192`, or `256` bits. For `"hmac"`,
 * `options.length` may be any positive multiple of `8` bits.
 *
 * @param type - Key type (`"aes"` or `"hmac"`).
 * @param options - Key options specifying `length` in bits.
 * @returns A `"secret"` {@link KeyObject}.
 * @throws {RangeError} If `options.length` is invalid for `type` or not a positive multiple of 8 bits.
 * @example
 * ```ts
 * import { generateKeySync } from "crypto";
 *
 * const aesKey = generateKeySync("aes", { length: 256 });
 * console.log(aesKey.symmetricKeySize); // 32
 * ```
 */
export function generateKeySync(type: string, options: GenerateKeyOptions): KeyObject {
  const bits = Math.trunc(options.length);
  if (type === "aes" && bits !== 128 && bits !== 192 && bits !== 256) {
    throw new RangeError("AES key length must be 128, 192, or 256 bits");
  }
  if (bits <= 0 || bits % 8 !== 0) {
    throw new RangeError("Key length must be a positive multiple of 8 bits");
  }
  return createSecretKey(randomBytes(bits / 8));
}

/**
 * Asynchronously generates a cryptographically random symmetric secret key.
 *
 * @param type - Key type (`"aes"` or `"hmac"`).
 * @param options - Key options specifying `length` in bits.
 * @returns A promise resolving to a `"secret"` {@link KeyObject}.
 * @throws {RangeError} If `options.length` is invalid.
 */
export async function generateKey(type: string, options: GenerateKeyOptions): Promise<KeyObject> {
  return generateKeySync(type, options);
}

/**
 * Generates `size` cryptographically strong pseudorandom bytes from the OS CSPRNG.
 *
 * Suitable for generating encryption keys, IVs/nonces, salts, and security tokens.
 *
 * @param size - Non-negative number of bytes to generate.
 * @returns A `Buffer` of length `size` filled with random bytes.
 * @throws {Error} If `size` is negative or the CSPRNG fails.
 * @example
 * ```ts
 * import { randomBytes } from "crypto";
 *
 * const token = randomBytes(32).toString("hex");
 * const iv = randomBytes(12);
 * ```
 */
export function randomBytes(size: number): Buffer {
  return new Buffer(_crypto.randomBytes(f64(Math.trunc(size))));
}

/**
 * Synchronously fills a portion of `buffer` in place with cryptographically strong random bytes.
 *
 * @param buffer - Target buffer to mutate in place.
 * @param offset - Starting byte offset in `buffer` (defaults to `0`).
 * @param size - Number of bytes to write (defaults to `buffer.length - offset`).
 * @returns The mutated `buffer`.
 * @example
 * ```ts
 * import { randomFillSync } from "crypto";
 * import { Buffer } from "buffer";
 *
 * const buf = Buffer.alloc(16);
 * randomFillSync(buf, 4, 8);
 * ```
 */
export function randomFillSync(buffer: Buffer, offset?: number, size?: number): Buffer {
  const off = offset !== undefined ? Math.trunc(offset) : 0;
  const len = size !== undefined ? Math.trunc(size) : buffer.length - off;
  const rnd = _crypto.randomBytes(f64(len));
  for (let i: number = 0; i < rnd.length && off + f64(i) < buffer.length; i++) {
    buffer[f64(off) + i] = f64(rnd[i]);
  }
  return buffer;
}

/**
 * Generates a random RFC 4122 version 4 UUID string using the OS CSPRNG.
 *
 * @returns A lowercase UUID v4 string (e.g. `"550e8400-e29b-41d4-a716-446655440000"`).
 * @example
 * ```ts
 * import { randomUUID } from "crypto";
 *
 * const requestId = randomUUID();
 * ```
 */
export function randomUUID(): string {
  return _crypto.randomUuid();
}

/**
 * Returns a cryptographically random integer `n` uniformly distributed in `[min, max)`.
 *
 * Uses rejection sampling to avoid modulo bias. When called with a single argument
 * `randomInt(max)`, `min` defaults to `0` so the result is in `[0, max)`.
 *
 * @param min - Inclusive lower bound (or exclusive upper bound if `max` is omitted).
 * @param max - Exclusive upper bound (must be strictly greater than `min`).
 * @returns Uniformly distributed random integer `n` where `min <= n < max`.
 * @throws {Error} If `max <= min` or bounds are invalid.
 * @example
 * ```ts
 * import { randomInt } from "crypto";
 *
 * const dieRoll = randomInt(1, 7);       // 1..6 inclusive
 * const otp = randomInt(100000, 1000000); // 6-digit code
 * const index = randomInt(10);            // 0..9
 * ```
 */
export function randomInt(min: number, max?: number): number {
  if (max === undefined) {
    return _crypto.randomInt(0, min);
  }
  return _crypto.randomInt(min, max);
}

/**
 * Compares two `Buffer`s in constant time to prevent timing side-channel leaks.
 *
 * Always use `timingSafeEqual` (instead of `===` or `Buffer.equals`) when comparing
 * HMAC digests, derived password hashes, or API secrets. Both buffers must have the
 * exact same byte length.
 *
 * @param a - First buffer.
 * @param b - Second buffer (must have the same byte length as `a`).
 * @returns `true` if `a` and `b` have identical byte contents, otherwise `false`.
 * @throws {Error} If `a.length !== b.length`.
 * @example
 * ```ts
 * import { createHmac, timingSafeEqual } from "crypto";
 * import { Buffer } from "buffer";
 *
 * const expected = createHmac("sha256", "secret").update("body").digest();
 * const received = Buffer.from(expected.toString("hex"), "hex");
 * if (expected.length === received.length && timingSafeEqual(expected, received)) {
 *   console.log("HMAC verified");
 * }
 * ```
 */
export function timingSafeEqual(a: Buffer, b: Buffer): boolean {
  return _crypto.timingSafeEqual(a._raw(), b._raw());
}

/**
 * Synchronously derives a key using Password-Based Key Derivation Function 2 (PBKDF2, RFC 2898).
 *
 * Use a unique random salt of at least 16 bytes per password and a high iteration count
 * (e.g. `100_000`+ with `"sha256"` or `"sha512"`). For non-blocking operation on the
 * event loop, prefer async {@link pbkdf2}.
 *
 * @param password - Input password bytes or UTF-8 string.
 * @param salt - Unique cryptographic salt (`Buffer` or string).
 * @param iterations - Positive iteration count.
 * @param keylen - Desired derived key length in bytes.
 * @param digest - HMAC digest algorithm name (e.g. `"sha256"`, `"sha512"`).
 * @returns Derived key `Buffer` of length `keylen`.
 * @throws {Error} If `digest` is unsupported or `iterations`/`keylen` are invalid.
 * @example
 * ```ts
 * import { pbkdf2Sync, randomBytes } from "crypto";
 *
 * const salt = randomBytes(16);
 * const derived = pbkdf2Sync("correct horse battery staple", salt, 100000, 32, "sha256");
 * console.log(derived.toString("hex"));
 * ```
 */
export function pbkdf2Sync(
  password: BinaryLike,
  salt: BinaryLike,
  iterations: number,
  keylen: number,
  digest: string
): Buffer {
  return new Buffer(
    _crypto.pbkdf2Sync(
      toBytes(password, "utf8"),
      toBytes(salt, "utf8"),
      f64(Math.trunc(iterations)),
      f64(Math.trunc(keylen)),
      digest
    )
  );
}

/**
 * Asynchronously derives a key using PBKDF2 (RFC 2898) without blocking the event loop.
 *
 * @param password - Input password bytes or UTF-8 string.
 * @param salt - Unique cryptographic salt (at least 16 random bytes recommended).
 * @param iterations - Positive iteration count (e.g. `100_000`+).
 * @param keylen - Desired derived key length in bytes.
 * @param digest - HMAC digest algorithm name (e.g. `"sha256"`, `"sha512"`).
 * @returns A promise resolving to the derived key `Buffer` of length `keylen`.
 * @throws {Error} Rejects if `digest` is unsupported or parameters are invalid.
 * @example
 * ```ts
 * import { pbkdf2, randomBytes } from "crypto";
 *
 * const salt = randomBytes(16);
 * const key = await pbkdf2("user-password", salt, 100000, 32, "sha512");
 * console.log(key.length); // 32
 * ```
 */
export async function pbkdf2(
  password: BinaryLike,
  salt: BinaryLike,
  iterations: number,
  keylen: number,
  digest: string
): Promise<Buffer> {
  const out = await _crypto.pbkdf2Async(
    toBytes(password, "utf8"),
    toBytes(salt, "utf8"),
    f64(Math.trunc(iterations)),
    f64(Math.trunc(keylen)),
    digest
  );
  return new Buffer(out);
}

/**
 * Synchronously derives a key using HMAC-based Extract-and-Expand Key Derivation Function (HKDF, RFC 5869).
 *
 * Designed for deriving domain-separated symmetric keys from high-entropy input keying
 * material (such as a Diffie-Hellman shared secret). **Not** intended for low-entropy
 * user passwords — use {@link scrypt} or {@link pbkdf2} for password hashing.
 *
 * @param digest - Underlying hash algorithm name (e.g. `"sha256"`, `"sha512"`).
 * @param ikm - Input keying material (`Buffer` or UTF-8 string).
 * @param salt - Optional non-secret salt value (may be empty `""` or random bytes).
 * @param info - Application-specific context/domain separation string or bytes.
 * @param keylen - Desired derived key length in bytes (at most `255 * hashLength`).
 * @returns Derived key `Buffer` of length `keylen`.
 * @throws {Error} If `digest` is unsupported or `keylen` exceeds the maximum for `digest`.
 * @example
 * ```ts
 * import { hkdfSync, randomBytes } from "crypto";
 *
 * const ikm = randomBytes(32);
 * const salt = randomBytes(16);
 * const encKey = hkdfSync("sha256", ikm, salt, "app:v1:aes-key", 32);
 * console.log(encKey.length); // 32
 * ```
 */
export function hkdfSync(
  digest: string,
  ikm: BinaryLike,
  salt: BinaryLike,
  info: BinaryLike,
  keylen: number
): Buffer {
  return new Buffer(
    _crypto.hkdfSync(
      digest,
      toBytes(ikm, "utf8"),
      toBytes(salt, "utf8"),
      toBytes(info, "utf8"),
      f64(Math.trunc(keylen))
    )
  );
}

/**
 * Asynchronously derives a key using HKDF (RFC 5869).
 *
 * @param digest - Underlying hash algorithm name (e.g. `"sha256"`, `"sha512"`).
 * @param ikm - High-entropy input keying material.
 * @param salt - Optional salt value.
 * @param info - Application-specific context/domain separation bytes or string.
 * @param keylen - Desired derived key length in bytes.
 * @returns A promise resolving to the derived key `Buffer` of length `keylen`.
 * @throws {Error} Rejects if `digest` is unsupported or `keylen` exceeds `255 * hashLength`.
 * @example
 * ```ts
 * import { hkdf, randomBytes } from "crypto";
 *
 * const key = await hkdf("sha256", randomBytes(32), randomBytes(16), "session-key", 32);
 * console.log(key.toString("hex"));
 * ```
 */
export async function hkdf(
  digest: string,
  ikm: BinaryLike,
  salt: BinaryLike,
  info: BinaryLike,
  keylen: number
): Promise<Buffer> {
  const out = await _crypto.hkdfAsync(
    digest,
    toBytes(ikm, "utf8"),
    toBytes(salt, "utf8"),
    toBytes(info, "utf8"),
    f64(Math.trunc(keylen))
  );
  return new Buffer(out);
}

function resolveScrypt(options?: ScryptOptions): { n: number; r: number; p: number; maxmem: number } {
  let n = 16384;
  let r: number = 8;
  let p: number = 1;
  let maxmem = 32 * 1024 * 1024;
  if (options !== undefined) {
    if (options.N !== undefined) n = options.N;
    if (options.cost !== undefined) n = options.cost;
    if (options.r !== undefined) r = f64(Math.trunc(options.r));
    if (options.blockSize !== undefined) r = f64(Math.trunc(options.blockSize));
    if (options.p !== undefined) p = f64(Math.trunc(options.p));
    if (options.parallelization !== undefined) p = f64(Math.trunc(options.parallelization));
    if (options.maxmem !== undefined) maxmem = options.maxmem;
  }
  return { n, r, p, maxmem };
}

/**
 * Synchronously derives a key using the memory-hard scrypt KDF (RFC 7914).
 *
 * Recommended for password hashing because its memory cost (`~128 * N * r` bytes) resists
 * GPU/ASIC brute-force attacks. Defaults to `N = 16384`, `r = 8`, `p = 1`, `maxmem = 32 MiB`.
 * For non-blocking execution, prefer async {@link scrypt}.
 *
 * @param password - Input password bytes or UTF-8 string.
 * @param salt - Unique cryptographic salt (at least 16 random bytes recommended).
 * @param keylen - Desired derived key length in bytes.
 * @param options - Optional scrypt cost (`N`/`cost`), block size (`r`/`blockSize`), parallelization (`p`/`parallelization`), and `maxmem`.
 * @returns Derived key `Buffer` of length `keylen`.
 * @throws {Error} If parameters are invalid (e.g. `N` not a power of 2) or memory exceeds `maxmem`.
 * @example
 * ```ts
 * import { scryptSync, randomBytes } from "crypto";
 *
 * const salt = randomBytes(16);
 * const hash = scryptSync("my-password", salt, 32, { N: 16384, r: 8, p: 1 });
 * console.log(hash.toString("hex"));
 * ```
 */
export function scryptSync(
  password: BinaryLike,
  salt: BinaryLike,
  keylen: number,
  options?: ScryptOptions
): Buffer {
  const opts = resolveScrypt(options);
  return new Buffer(
    _crypto.scryptSync(
      toBytes(password, "utf8"),
      toBytes(salt, "utf8"),
      f64(Math.trunc(keylen)),
      opts.n,
      opts.r,
      opts.p,
      opts.maxmem
    )
  );
}

/**
 * Asynchronously derives a key using the memory-hard scrypt KDF (RFC 7914) without
 * blocking the event loop.
 *
 * Defaults to `N = 16384`, `r = 8`, `p = 1`, and `maxmem = 32 MiB`. Pair with
 * {@link timingSafeEqual} when verifying stored password hashes.
 *
 * @param password - Input password bytes or UTF-8 string.
 * @param salt - Unique cryptographic salt (at least 16 random bytes recommended).
 * @param keylen - Desired derived key length in bytes.
 * @param options - Optional scrypt cost (`N`/`cost`), block size (`r`/`blockSize`), parallelization (`p`/`parallelization`), and `maxmem`.
 * @returns A promise resolving to the derived key `Buffer` of length `keylen`.
 * @throws {Error} Rejects if parameters are invalid or memory requirements exceed `maxmem`.
 * @example
 * ```ts
 * import { scrypt, randomBytes, timingSafeEqual } from "crypto";
 *
 * const salt = randomBytes(16);
 * const derived = await scrypt("secret-password", salt, 32);
 * const check = await scrypt("secret-password", salt, 32);
 * console.log(timingSafeEqual(derived, check)); // true
 * ```
 */
export async function scrypt(
  password: BinaryLike,
  salt: BinaryLike,
  keylen: number,
  options?: ScryptOptions
): Promise<Buffer> {
  const opts = resolveScrypt(options);
  const out = await _crypto.scryptAsync(
    toBytes(password, "utf8"),
    toBytes(salt, "utf8"),
    f64(Math.trunc(keylen)),
    opts.n,
    opts.r,
    opts.p,
    opts.maxmem
  );
  return new Buffer(out);
}

/**
 * Returns the list of supported hash algorithm names.
 *
 * @returns Array of supported hash algorithm identifiers.
 */
export function getHashes(): string[] {
  return _crypto.getHashes();
}

/**
 * Returns the list of supported symmetric cipher algorithm names.
 *
 * @returns Array of supported cipher algorithm identifiers.
 */
export function getCiphers(): string[] {
  return _crypto.getCiphers();
}

/**
 * Returns the list of supported elliptic curve names.
 *
 * @returns Array of supported curve identifiers.
 */
export function getCurves(): string[] {
  return _crypto.getCurves();
}

class CryptoModule {
  constants: CryptoConstants = constants;
  Hash = Hash;
  Hmac = Hmac;
  Cipheriv = Cipheriv;
  Decipheriv = Decipheriv;
  Sign = Sign;
  Verify = Verify;
  KeyObject = KeyObject;
  ECDH = ECDH;

  createHash(alg: string, options?: HashOptions): Hash {
    return createHash(alg, options);
  }
  createHmac(alg: string, key: BinaryLike | KeyObject): Hmac {
    return createHmac(alg, key);
  }
  hash(alg: string, data: BinaryLike, enc?: string): string {
    return hash(alg, data, enc);
  }
  hashBuffer(alg: string, data: BinaryLike): Buffer {
    return hashBuffer(alg, data);
  }
  createCipheriv(
    alg: string,
    key: BinaryLike | KeyObject,
    iv: BinaryLike | null,
    options?: CipherOptions
  ): Cipheriv {
    return createCipheriv(alg, key, iv, options);
  }
  createDecipheriv(
    alg: string,
    key: BinaryLike | KeyObject,
    iv: BinaryLike | null,
    options?: CipherOptions
  ): Decipheriv {
    return createDecipheriv(alg, key, iv, options);
  }
  createSign(alg: string): Sign {
    return createSign(alg);
  }
  createVerify(alg: string): Verify {
    return createVerify(alg);
  }
  sign(alg: string | null | undefined, data: BinaryLike, key: KeyInput): Buffer {
    return sign(alg, data, key);
  }
  verify(
    alg: string | null | undefined,
    data: BinaryLike,
    key: KeyInput,
    sig: BinaryLike
  ): boolean {
    return verify(alg, data, key, sig);
  }
  createPublicKey(key: KeyInput): KeyObject {
    return createPublicKey(key);
  }
  createPrivateKey(key: KeyInput): KeyObject {
    return createPrivateKey(key);
  }
  createSecretKey(key: BinaryLike, enc?: string): KeyObject {
    return createSecretKey(key, enc);
  }
  generateKeyPairSync(type: string, options?: KeyPairOptions): KeyPairResult {
    return generateKeyPairSync(type, options);
  }
  generateKeyPairPemSync(type: string, options?: KeyPairOptions): PemKeyPairResult {
    return generateKeyPairPemSync(type, options);
  }
  generateKeyPair(type: string, options?: KeyPairOptions): Promise<KeyPairResult> {
    return generateKeyPair(type, options);
  }
  generateKeySync(type: string, options: GenerateKeyOptions): KeyObject {
    return generateKeySync(type, options);
  }
  generateKey(type: string, options: GenerateKeyOptions): Promise<KeyObject> {
    return generateKey(type, options);
  }
  publicEncrypt(key: KeyInput, buffer: BinaryLike): Buffer {
    return publicEncrypt(key, buffer);
  }
  privateDecrypt(key: KeyInput, buffer: BinaryLike): Buffer {
    return privateDecrypt(key, buffer);
  }
  createECDH(curve: string): ECDH {
    return createECDH(curve);
  }
  diffieHellman(options: DiffieHellmanOptions): Buffer {
    return diffieHellman(options);
  }
  randomBytes(size: number): Buffer {
    return randomBytes(size);
  }
  randomFillSync(buf: Buffer, off?: number, size?: number): Buffer {
    return randomFillSync(buf, off, size);
  }
  randomUUID(): string {
    return randomUUID();
  }
  randomInt(min: number, max?: number): number {
    return randomInt(min, max);
  }
  timingSafeEqual(a: Buffer, b: Buffer): boolean {
    return timingSafeEqual(a, b);
  }
  pbkdf2Sync(p: BinaryLike, s: BinaryLike, it: number, kl: number, d: string): Buffer {
    return pbkdf2Sync(p, s, it, kl, d);
  }
  pbkdf2(p: BinaryLike, s: BinaryLike, it: number, kl: number, d: string): Promise<Buffer> {
    return pbkdf2(p, s, it, kl, d);
  }
  hkdfSync(d: string, ikm: BinaryLike, salt: BinaryLike, info: BinaryLike, kl: number): Buffer {
    return hkdfSync(d, ikm, salt, info, kl);
  }
  hkdf(d: string, ikm: BinaryLike, salt: BinaryLike, info: BinaryLike, kl: number): Promise<Buffer> {
    return hkdf(d, ikm, salt, info, kl);
  }
  scryptSync(p: BinaryLike, s: BinaryLike, kl: number, opts?: ScryptOptions): Buffer {
    return scryptSync(p, s, kl, opts);
  }
  scrypt(p: BinaryLike, s: BinaryLike, kl: number, opts?: ScryptOptions): Promise<Buffer> {
    return scrypt(p, s, kl, opts);
  }
  getHashes(): string[] {
    return getHashes();
  }
  getCiphers(): string[] {
    return getCiphers();
  }
  getCurves(): string[] {
    return getCurves();
  }
}

/** Default export exposing all `crypto` classes, functions, and constants on a single object. */
export default new CryptoModule();
