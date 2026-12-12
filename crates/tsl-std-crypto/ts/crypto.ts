/**
 * Cryptographic primitives, key management, and secure randomness (`tsl:crypto`).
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
 * import * as crypto from "tsl:crypto";
 *
 * const digest = crypto.createHash("sha256").update("hello").digest("hex");
 * const id = crypto.randomUUID();
 * ```
 */

import * as _crypto from "host:tsl_std_crypto";
import { Buffer } from "tsl:buffer";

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
    return data._bytes;
  }
  if (data instanceof KeyObject) {
    return data._bytes;
  }
  return Buffer.from(data, encoding !== undefined ? encoding : "utf8")._bytes;
}

interface ExtractedKey {
  bytes: u8[];
  format: string;
  padding: i32;
  saltLength: i32;
  dsaEncoding: string;
  oaepHash: string;
  oaepLabel: u8[];
}

function extractKeyInput(key: KeyInput): ExtractedKey {
  let bytes: u8[] = [];
  let format = "pem";
  let padding: i32 = i32(0);
  let saltLength: i32 = i32(-2);
  let dsaEncoding = "der";
  let oaepHash = "sha1";
  let oaepLabel: u8[] = [];

  if (key instanceof KeyObject) {
    bytes = key._bytes;
    format = key._format;
  } else if (key instanceof Buffer) {
    bytes = key._bytes;
    format = "pem";
  } else if (typeof key === "string") {
    bytes = Buffer.from(key, "utf8")._bytes;
    format = "pem";
  } else {
    const inner = key.key;
    if (inner instanceof KeyObject) {
      bytes = inner._bytes;
      format = inner._format;
    } else if (inner instanceof Buffer) {
      bytes = inner._bytes;
    } else {
      bytes = Buffer.from(inner, "utf8")._bytes;
    }
    if (key.format !== undefined) format = key.format;
    if (key.padding !== undefined) padding = i32(Math.trunc(key.padding));
    if (key.saltLength !== undefined) saltLength = i32(Math.trunc(key.saltLength));
    if (key.dsaEncoding !== undefined) dsaEncoding = key.dsaEncoding;
    if (key.oaepHash !== undefined) oaepHash = key.oaepHash;
    if (key.oaepLabel !== undefined) oaepLabel = toBytes(key.oaepLabel, "utf8");
  }
  return { bytes, format, padding, saltLength, dsaEncoding, oaepHash, oaepLabel };
}

/**
 * Represents a symmetric (`"secret"`) or asymmetric (`"public"` / `"private"`) cryptographic key.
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
   * For `"secret"` keys, returns the raw bytes as a `Buffer`. For asymmetric
   * keys, returns a PEM `string` (default) or a DER `Buffer` when `options.format === "der"`.
   *
   * @param options - Optional export `type` (e.g. `"spki"`, `"pkcs8"`) and `format` (`"pem"` or `"der"`).
   * @returns Exported key as a `string` or `Buffer`.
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
 * @param key - Secret key bytes as a `Buffer` or string.
 * @param encoding - Optional character encoding when `key` is a string (defaults to `"utf8"`).
 * @returns A secret {@link KeyObject}.
 */
export function createSecretKey(key: BinaryLike, encoding?: string): KeyObject {
  const bytes = toBytes(key, encoding);
  return new KeyObject("secret", bytes, "raw");
}

/**
 * Creates a `"private"` {@link KeyObject} from PEM, DER, or an existing private {@link KeyObject}.
 *
 * @param key - Private key input.
 * @returns A private {@link KeyObject}.
 * @throws {TypeError} If `key` is a `KeyObject` whose `type` is not `"private"`.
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
 * @param key - Public or private key input.
 * @returns A public {@link KeyObject}.
 * @throws {TypeError} If `key` is a `"secret"` `KeyObject`.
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
  _outputLength: i32;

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
        ? i32(Math.trunc(options.outputLength))
        : i32(-1);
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
    for (let i: i32 = 0; i < bs.length; i++) {
      this._chunks.push(bs[i]);
    }
    return this;
  }

  /**
   * Creates a deep copy of the current `Hash` state so it can be finalized independently.
   *
   * @param options - Optional override for `outputLength`.
   * @returns A new {@link Hash} containing the data accumulated so far.
   */
  copy(options?: HashOptions): Hash {
    const h = new Hash(this._alg, options);
    if (options === undefined || options.outputLength === undefined) {
      h._outputLength = this._outputLength;
    }
    for (let i: i32 = 0; i < this._chunks.length; i++) {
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
    for (let i: i32 = 0; i < bs.length; i++) {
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
  _authTagLength: i32;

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
        ? i32(Math.trunc(options.authTagLength))
        : i32(0);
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
   * @param buffer - Additional authenticated data.
   * @param _options - Optional AAD options.
   * @returns `this` for method chaining.
   */
  setAAD(buffer: BinaryLike, _options?: SetAADOptions): Cipheriv {
    const bs = toBytes(buffer, "utf8");
    for (let i: i32 = 0; i < bs.length; i++) {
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
    for (let i: i32 = 0; i < bs.length; i++) {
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
    const tagLen = i32(f64(packed[0]));
    if (tagLen > 0) {
      const t: u8[] = [];
      for (let i: i32 = 0; i < tagLen; i++) {
        t.push(packed[1 + i]);
      }
      this._tag = new Buffer(t);
    }
    const ct: u8[] = [];
    for (let i: i32 = 1 + tagLen; i < packed.length; i++) {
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
   * @returns Authentication tag `Buffer`.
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
   * @param buffer - Additional authenticated data matching what was used during encryption.
   * @param _options - Optional AAD options.
   * @returns `this` for method chaining.
   */
  setAAD(buffer: BinaryLike, _options?: SetAADOptions): Decipheriv {
    const bs = toBytes(buffer, "utf8");
    for (let i: i32 = 0; i < bs.length; i++) {
      this._aad.push(bs[i]);
    }
    return this;
  }

  /**
   * Sets the expected AEAD authentication tag prior to calling {@link final}.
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
    for (let i: i32 = 0; i < bs.length; i++) {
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
    for (let i: i32 = 0; i < bs.length; i++) {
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
    for (let i: i32 = 0; i < bs.length; i++) {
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
  _id: i32;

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
 * Creates and returns a {@link Hash} object for generating cryptographic digests.
 *
 * @param algorithm - Hash algorithm name (see {@link getHashes}).
 * @param options - Optional XOF output length configuration.
 * @returns A new {@link Hash} instance.
 * @example
 * ```ts
 * const hex = createHash("sha256").update("hello").digest("hex");
 * ```
 */
export function createHash(algorithm: string, options?: HashOptions): Hash {
  return new Hash(algorithm, options);
}

/**
 * Creates and returns an {@link Hmac} object using the given `algorithm` and `key`.
 *
 * @param algorithm - Hash algorithm name (e.g. `"sha256"`).
 * @param key - Shared HMAC key.
 * @returns A new {@link Hmac} instance.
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
  return new Buffer(_crypto.hash(algorithm, toBytes(data, "utf8"), i32(-1)));
}

/**
 * One-shot helper that computes the cryptographic digest of `data` as an encoded string.
 *
 * @param algorithm - Hash algorithm name (e.g. `"sha256"`).
 * @param data - Input string (UTF-8) or `Buffer`.
 * @param outputEncoding - Output string encoding (defaults to `"hex"`).
 * @returns Encoded digest string.
 */
export function hash(algorithm: string, data: BinaryLike, outputEncoding?: string): string {
  const enc = outputEncoding !== undefined ? outputEncoding : "hex";
  return hashBuffer(algorithm, data).toString(enc);
}

/**
 * Creates and returns a {@link Cipheriv} object for symmetric encryption.
 *
 * @param algorithm - Cipher algorithm name (see {@link getCiphers}).
 * @param key - Encryption key.
 * @param iv - Initialization vector / nonce, or `null`.
 * @param options - Optional AEAD options (`authTagLength`).
 * @returns A new {@link Cipheriv} instance.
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
 * Creates and returns a {@link Decipheriv} object for symmetric decryption.
 *
 * @param algorithm - Cipher algorithm name (see {@link getCiphers}).
 * @param key - Decryption key.
 * @param iv - Initialization vector / nonce, or `null`.
 * @param options - Optional cipher options.
 * @returns A new {@link Decipheriv} instance.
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
 * @param algorithm - Digest algorithm name (e.g. `"SHA256"`).
 * @returns A new {@link Sign} instance.
 */
export function createSign(algorithm: string): Sign {
  return new Sign(algorithm);
}

/**
 * Creates and returns a {@link Verify} object for incremental signature verification.
 *
 * @param algorithm - Digest algorithm name (e.g. `"SHA256"`).
 * @returns A new {@link Verify} instance.
 */
export function createVerify(algorithm: string): Verify {
  return new Verify(algorithm);
}

/**
 * One-shot digital signature calculation over `data` using `key`.
 *
 * Pass `null` or `undefined` for `algorithm` when signing with Ed25519/Ed448 keys.
 *
 * @param algorithm - Digest algorithm name, or `null`/`undefined` for pure EdDSA.
 * @param data - Message bytes or UTF-8 string to sign.
 * @param key - Private key input.
 * @returns Raw signature `Buffer`.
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
 * @param algorithm - Digest algorithm name, or `null`/`undefined` for pure EdDSA.
 * @param data - Original message bytes or UTF-8 string.
 * @param key - Public key input.
 * @param signature - Signature bytes to verify.
 * @returns `true` if the signature is valid, otherwise `false`.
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
 * Encrypts `buffer` with an RSA public key (defaults to OAEP padding).
 *
 * @param key - Public key (or {@link KeyObjectInput} specifying `padding`, `oaepHash`, `oaepLabel`).
 * @param buffer - Plaintext data to encrypt.
 * @returns Ciphertext `Buffer`.
 */
export function publicEncrypt(key: KeyInput, buffer: BinaryLike): Buffer {
  const k = extractKeyInput(key);
  const pad = k.padding === 0 ? constants.RSA_PKCS1_OAEP_PADDING : f64(k.padding);
  return new Buffer(
    _crypto.publicEncrypt(
      k.bytes,
      k.format,
      toBytes(buffer, "utf8"),
      i32(Math.trunc(pad)),
      k.oaepHash,
      k.oaepLabel
    )
  );
}

/**
 * Decrypts `buffer` previously encrypted with {@link publicEncrypt} using an RSA private key.
 *
 * @param key - Private key (or {@link KeyObjectInput} matching the encryption padding/OAEP options).
 * @param buffer - Ciphertext data to decrypt.
 * @returns Decrypted plaintext `Buffer`.
 */
export function privateDecrypt(key: KeyInput, buffer: BinaryLike): Buffer {
  const k = extractKeyInput(key);
  const pad = k.padding === 0 ? constants.RSA_PKCS1_OAEP_PADDING : f64(k.padding);
  return new Buffer(
    _crypto.privateDecrypt(
      k.bytes,
      k.format,
      toBytes(buffer, "utf8"),
      i32(Math.trunc(pad)),
      k.oaepHash,
      k.oaepLabel
    )
  );
}

/**
 * Creates an {@link ECDH} key exchange instance for `curveName`.
 *
 * @param curveName - Named elliptic curve (see {@link getCurves}).
 * @returns A new {@link ECDH} instance.
 */
export function createECDH(curveName: string): ECDH {
  return new ECDH(curveName);
}

/**
 * Computes a Diffie-Hellman / X25519 / ECDH shared secret from a private and peer public key.
 *
 * @param options - Object containing `privateKey` and `publicKey`.
 * @returns Shared secret `Buffer`.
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
    i32(f64(packed[0])) |
    (i32(f64(packed[1])) << 8) |
    (i32(f64(packed[2])) << 16) |
    (i32(f64(packed[3])) << 24);
  const pubBytes: u8[] = [];
  for (let i: i32 = 0; i < pubLen; i++) {
    pubBytes.push(packed[4 + i]);
  }
  const privBytes: u8[] = [];
  for (let i: i32 = 4 + pubLen; i < packed.length; i++) {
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
 * @param type - Key type (e.g. `"rsa"`, `"ec"`, `"ed25519"`, `"x25519"`).
 * @param options - Algorithm-specific options (`modulusLength`, `namedCurve`, key encodings).
 * @returns A {@link KeyPairResult} containing `publicKey` and `privateKey` {@link KeyObject}s.
 * @example
 * ```ts
 * const { publicKey, privateKey } = generateKeyPairSync("ed25519");
 * ```
 */
export function generateKeyPairSync(type: string, options?: KeyPairOptions): KeyPairResult {
  let modLen: i32 = i32(2048);
  let curve = "";
  let pubType = "spki";
  let privType = "pkcs8";

  if (options !== undefined) {
    if (options.modulusLength !== undefined) modLen = i32(Math.trunc(options.modulusLength));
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
 * @param type - Key type (e.g. `"rsa"`, `"ec"`, `"ed25519"`, `"x25519"`).
 * @param options - Algorithm-specific options and PEM encoding types.
 * @returns A {@link PemKeyPairResult} containing PEM-encoded `publicKey` and `privateKey` strings.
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
 * Asynchronously generates an asymmetric key pair of the specified `type`.
 *
 * @param type - Key type (e.g. `"rsa"`, `"ec"`, `"ed25519"`, `"x25519"`).
 * @param options - Algorithm-specific options (`modulusLength`, `namedCurve`, key encodings).
 * @returns A promise resolving to a {@link KeyPairResult}.
 */
export async function generateKeyPair(
  type: string,
  options?: KeyPairOptions
): Promise<KeyPairResult> {
  let modLen: i32 = i32(2048);
  let curve = "";
  let pubType = "spki";
  let privType = "pkcs8";

  if (options !== undefined) {
    if (options.modulusLength !== undefined) modLen = i32(Math.trunc(options.modulusLength));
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
 * @param type - Key type (`"aes"` or `"hmac"`).
 * @param options - Key options specifying `length` in bits.
 * @returns A `"secret"` {@link KeyObject}.
 * @throws {RangeError} If `options.length` is invalid for `type` or not a positive multiple of 8 bits.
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
 * Generates `size` cryptographically strong pseudorandom bytes.
 *
 * @param size - Number of bytes to generate.
 * @returns A `Buffer` of length `size` filled with random bytes.
 */
export function randomBytes(size: number): Buffer {
  return new Buffer(_crypto.randomBytes(i32(Math.trunc(size))));
}

/**
 * Synchronously fills a portion of `buffer` in place with cryptographically strong random bytes.
 *
 * @param buffer - Target buffer to fill.
 * @param offset - Starting byte offset in `buffer` (defaults to `0`).
 * @param size - Number of bytes to write (defaults to `buffer.length - offset`).
 * @returns The mutated `buffer`.
 */
export function randomFillSync(buffer: Buffer, offset?: number, size?: number): Buffer {
  const off = offset !== undefined ? Math.trunc(offset) : 0;
  const len = size !== undefined ? Math.trunc(size) : buffer.length - off;
  const rnd = _crypto.randomBytes(i32(len));
  for (let i: i32 = 0; i < rnd.length && off + f64(i) < buffer.length; i++) {
    buffer._bytes[i32(off) + i] = rnd[i];
  }
  return buffer;
}

/**
 * Generates a random RFC 4122 version 4 UUID string.
 *
 * @returns A lowercase UUID v4 string (e.g. `"550e8400-e29b-41d4-a716-446655440000"`).
 */
export function randomUUID(): string {
  return _crypto.randomUuid();
}

/**
 * Returns a cryptographically random integer `n` such that `min <= n < max`.
 *
 * If only one argument is provided, it is treated as `max` with `min = 0`.
 *
 * @param min - Inclusive lower bound (or exclusive upper bound if `max` is omitted).
 * @param max - Exclusive upper bound.
 * @returns Uniformly distributed random integer in `[min, max)`.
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
 * @param a - First buffer.
 * @param b - Second buffer (must have the same byte length as `a`).
 * @returns `true` if `a` and `b` have identical byte contents, otherwise `false`.
 */
export function timingSafeEqual(a: Buffer, b: Buffer): boolean {
  return _crypto.timingSafeEqual(a._bytes, b._bytes);
}

/**
 * Synchronously derives a key using Password-Based Key Derivation Function 2 (PBKDF2).
 *
 * @param password - Input password bytes or UTF-8 string.
 * @param salt - Cryptographic salt.
 * @param iterations - Iteration count.
 * @param keylen - Desired derived key length in bytes.
 * @param digest - HMAC digest algorithm name (e.g. `"sha256"`, `"sha512"`).
 * @returns Derived key `Buffer` of length `keylen`.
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
      i32(Math.trunc(iterations)),
      i32(Math.trunc(keylen)),
      digest
    )
  );
}

/**
 * Asynchronously derives a key using PBKDF2.
 *
 * @param password - Input password bytes or UTF-8 string.
 * @param salt - Cryptographic salt.
 * @param iterations - Iteration count.
 * @param keylen - Desired derived key length in bytes.
 * @param digest - HMAC digest algorithm name (e.g. `"sha256"`, `"sha512"`).
 * @returns A promise resolving to the derived key `Buffer`.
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
    i32(Math.trunc(iterations)),
    i32(Math.trunc(keylen)),
    digest
  );
  return new Buffer(out);
}

/**
 * Synchronously derives a key using HMAC-based Extract-and-Expand Key Derivation Function (HKDF, RFC 5869).
 *
 * @param digest - Underlying hash algorithm name (e.g. `"sha256"`).
 * @param ikm - Input keying material.
 * @param salt - Optional/non-secret salt value.
 * @param info - Application-specific context/info string or bytes.
 * @param keylen - Desired derived key length in bytes.
 * @returns Derived key `Buffer` of length `keylen`.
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
      i32(Math.trunc(keylen))
    )
  );
}

/**
 * Asynchronously derives a key using HKDF (RFC 5869).
 *
 * @param digest - Underlying hash algorithm name (e.g. `"sha256"`).
 * @param ikm - Input keying material.
 * @param salt - Salt value.
 * @param info - Application-specific context/info string or bytes.
 * @param keylen - Desired derived key length in bytes.
 * @returns A promise resolving to the derived key `Buffer`.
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
    i32(Math.trunc(keylen))
  );
  return new Buffer(out);
}

function resolveScrypt(options?: ScryptOptions): { n: number; r: i32; p: i32; maxmem: number } {
  let n = 16384;
  let r: i32 = i32(8);
  let p: i32 = i32(1);
  let maxmem = 32 * 1024 * 1024;
  if (options !== undefined) {
    if (options.N !== undefined) n = options.N;
    if (options.cost !== undefined) n = options.cost;
    if (options.r !== undefined) r = i32(Math.trunc(options.r));
    if (options.blockSize !== undefined) r = i32(Math.trunc(options.blockSize));
    if (options.p !== undefined) p = i32(Math.trunc(options.p));
    if (options.parallelization !== undefined) p = i32(Math.trunc(options.parallelization));
    if (options.maxmem !== undefined) maxmem = options.maxmem;
  }
  return { n, r, p, maxmem };
}

/**
 * Synchronously derives a key using the memory-hard scrypt KDF.
 *
 * @param password - Input password bytes or UTF-8 string.
 * @param salt - Cryptographic salt.
 * @param keylen - Desired derived key length in bytes.
 * @param options - Optional scrypt cost (`N`), block size (`r`), parallelization (`p`), and `maxmem`.
 * @returns Derived key `Buffer` of length `keylen`.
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
      i32(Math.trunc(keylen)),
      opts.n,
      opts.r,
      opts.p,
      opts.maxmem
    )
  );
}

/**
 * Asynchronously derives a key using the memory-hard scrypt KDF.
 *
 * @param password - Input password bytes or UTF-8 string.
 * @param salt - Cryptographic salt.
 * @param keylen - Desired derived key length in bytes.
 * @param options - Optional scrypt cost (`N`), block size (`r`), parallelization (`p`), and `maxmem`.
 * @returns A promise resolving to the derived key `Buffer`.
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
    i32(Math.trunc(keylen)),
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

/** Default export exposing all `tsl:crypto` classes, functions, and constants on a single object. */
export default new CryptoModule();
