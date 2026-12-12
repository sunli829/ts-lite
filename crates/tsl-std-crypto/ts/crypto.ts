import * as _crypto from "host:tsl_std_crypto";
import { Buffer } from "node:buffer";

export interface CryptoConstants {
  RSA_PKCS1_PADDING: number;
  RSA_NO_PADDING: number;
  RSA_PKCS1_OAEP_PADDING: number;
  RSA_PKCS1_PSS_PADDING: number;
  RSA_PSS_SALTLEN_DIGEST: number;
  RSA_PSS_SALTLEN_MAX_SIGN: number;
  RSA_PSS_SALTLEN_AUTO: number;
}

export const constants: CryptoConstants = {
  RSA_PKCS1_PADDING: 1,
  RSA_NO_PADDING: 3,
  RSA_PKCS1_OAEP_PADDING: 4,
  RSA_PKCS1_PSS_PADDING: 6,
  RSA_PSS_SALTLEN_DIGEST: -1,
  RSA_PSS_SALTLEN_MAX_SIGN: -2,
  RSA_PSS_SALTLEN_AUTO: -2,
};

export interface HashOptions {
  outputLength?: number;
}

export interface CipherOptions {
  authTagLength?: number;
}

export interface SetAADOptions {
  plaintextLength?: number;
}

export interface ScryptOptions {
  N?: number;
  cost?: number;
  r?: number;
  blockSize?: number;
  p?: number;
  parallelization?: number;
  maxmem?: number;
}

export interface KeyExportOptions {
  type?: string;
  format?: string;
}

export interface KeyPairOptions {
  modulusLength?: number;
  namedCurve?: string;
  publicKeyEncoding?: KeyExportOptions;
  privateKeyEncoding?: KeyExportOptions;
}

export interface GenerateKeyOptions {
  length: number;
}

export interface AsymmetricKeyDetails {
  modulusLength?: number;
  publicExponent?: number;
  namedCurve?: string;
}

export interface KeyObjectInput {
  key: string | Buffer | KeyObject;
  format?: string;
  type?: string;
  padding?: number;
  saltLength?: number;
  dsaEncoding?: string;
  oaepHash?: string;
  oaepLabel?: string | Buffer;
}

export interface DiffieHellmanOptions {
  privateKey: string | Buffer | KeyObject;
  publicKey: string | Buffer | KeyObject;
}

export interface KeyPairResult {
  publicKey: KeyObject;
  privateKey: KeyObject;
}

export interface PemKeyPairResult {
  publicKey: string;
  privateKey: string;
}

export type BinaryLike = string | Buffer;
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

export class KeyObject {
  type: string;
  asymmetricKeyType: string | undefined;
  symmetricKeySize: number | undefined;
  asymmetricKeyDetails: AsymmetricKeyDetails | undefined;
  _bytes: u8[];
  _format: string;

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

export function createSecretKey(key: BinaryLike, encoding?: string): KeyObject {
  const bytes = toBytes(key, encoding);
  return new KeyObject("secret", bytes, "raw");
}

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

export class Hash {
  _alg: string;
  _chunks: u8[];
  _finalized: boolean;
  _outputLength: i32;

  constructor(algorithm: string, options?: HashOptions) {
    this._alg = algorithm;
    this._chunks = [];
    this._finalized = false;
    this._outputLength =
      options !== undefined && options.outputLength !== undefined
        ? i32(Math.trunc(options.outputLength))
        : i32(-1);
  }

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

  digestBuffer(): Buffer {
    if (this._finalized) {
      throw new Error("Digest already called");
    }
    this._finalized = true;
    return new Buffer(_crypto.hash(this._alg, this._chunks, this._outputLength));
  }

  digest(): Buffer;
  digest(encoding: string): string;
  digest(encoding?: string): Buffer | string {
    const raw = this.digestBuffer();
    return encoding !== undefined ? raw.toString(encoding) : raw;
  }
}

export class Hmac {
  _alg: string;
  _key: u8[];
  _chunks: u8[];
  _finalized: boolean;

  constructor(algorithm: string, key: BinaryLike | KeyObject) {
    this._alg = algorithm;
    this._key = toBytes(key, "utf8");
    this._chunks = [];
    this._finalized = false;
  }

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

  digestBuffer(): Buffer {
    if (this._finalized) {
      throw new Error("Digest already called");
    }
    this._finalized = true;
    return new Buffer(_crypto.hmac(this._alg, this._key, this._chunks));
  }

  digest(): Buffer;
  digest(encoding: string): string;
  digest(encoding?: string): Buffer | string {
    const raw = this.digestBuffer();
    return encoding !== undefined ? raw.toString(encoding) : raw;
  }
}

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

  setAutoPadding(autoPadding?: boolean): Cipheriv {
    this._autoPadding = autoPadding !== undefined ? autoPadding : true;
    return this;
  }

  setAAD(buffer: BinaryLike, _options?: SetAADOptions): Cipheriv {
    const bs = toBytes(buffer, "utf8");
    for (let i: i32 = 0; i < bs.length; i++) {
      this._aad.push(bs[i]);
    }
    return this;
  }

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

  finalEncoded(outputEncoding: string): string {
    return this.final().toString(outputEncoding);
  }

  getAuthTag(): Buffer {
    if (this._tag === null) {
      throw new Error("Auth tag not available (call final() first on AEAD cipher)");
    }
    return this._tag;
  }
}

export class Decipheriv {
  _alg: string;
  _key: u8[];
  _iv: u8[];
  _aad: u8[];
  _tag: u8[];
  _buf: u8[];
  _finalized: boolean;
  _autoPadding: boolean;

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

  setAutoPadding(autoPadding?: boolean): Decipheriv {
    this._autoPadding = autoPadding !== undefined ? autoPadding : true;
    return this;
  }

  setAAD(buffer: BinaryLike, _options?: SetAADOptions): Decipheriv {
    const bs = toBytes(buffer, "utf8");
    for (let i: i32 = 0; i < bs.length; i++) {
      this._aad.push(bs[i]);
    }
    return this;
  }

  setAuthTag(tag: Buffer): Decipheriv {
    this._tag = tag.toBytes();
    return this;
  }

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

  finalEncoded(outputEncoding: string): string {
    return this.final().toString(outputEncoding);
  }
}

export class Sign {
  _alg: string;
  _buf: u8[];

  constructor(algorithm: string) {
    this._alg = algorithm;
    this._buf = [];
  }

  update(data: BinaryLike, inputEncoding?: string): Sign {
    const bs = toBytes(data, inputEncoding);
    for (let i: i32 = 0; i < bs.length; i++) {
      this._buf.push(bs[i]);
    }
    return this;
  }

  sign(privateKey: KeyInput): Buffer;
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

export class Verify {
  _alg: string;
  _buf: u8[];

  constructor(algorithm: string) {
    this._alg = algorithm;
    this._buf = [];
  }

  update(data: BinaryLike, inputEncoding?: string): Verify {
    const bs = toBytes(data, inputEncoding);
    for (let i: i32 = 0; i < bs.length; i++) {
      this._buf.push(bs[i]);
    }
    return this;
  }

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

export class ECDH {
  _id: i32;

  constructor(curveName: string) {
    this._id = _crypto.ecdhCreate(curveName);
  }

  generateKeys(): Buffer;
  generateKeys(encoding: string, format?: string): string;
  generateKeys(encoding?: string, format?: string): Buffer | string {
    const compressed = format === "compressed";
    const buf = new Buffer(_crypto.ecdhGenerateKeys(this._id, compressed));
    return encoding !== undefined ? buf.toString(encoding) : buf;
  }

  getPublicKey(): Buffer;
  getPublicKey(encoding: string, format?: string): string;
  getPublicKey(encoding?: string, format?: string): Buffer | string {
    const compressed = format === "compressed";
    const buf = new Buffer(_crypto.ecdhGetPublicKey(this._id, compressed));
    return encoding !== undefined ? buf.toString(encoding) : buf;
  }

  getPrivateKey(): Buffer;
  getPrivateKey(encoding: string): string;
  getPrivateKey(encoding?: string): Buffer | string {
    const buf = new Buffer(_crypto.ecdhGetPrivateKey(this._id));
    return encoding !== undefined ? buf.toString(encoding) : buf;
  }

  setPrivateKey(privateKey: BinaryLike, encoding?: string): void {
    _crypto.ecdhSetPrivateKey(this._id, toBytes(privateKey, encoding));
  }

  computeSecret(otherPublicKey: BinaryLike, inputEncoding?: string): Buffer;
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

export function createHash(algorithm: string, options?: HashOptions): Hash {
  return new Hash(algorithm, options);
}

export function createHmac(algorithm: string, key: BinaryLike | KeyObject): Hmac {
  return new Hmac(algorithm, key);
}

export function hashBuffer(algorithm: string, data: BinaryLike): Buffer {
  return new Buffer(_crypto.hash(algorithm, toBytes(data, "utf8"), i32(-1)));
}

export function hash(algorithm: string, data: BinaryLike, outputEncoding?: string): string {
  const enc = outputEncoding !== undefined ? outputEncoding : "hex";
  return hashBuffer(algorithm, data).toString(enc);
}

export function createCipheriv(
  algorithm: string,
  key: BinaryLike | KeyObject,
  iv: BinaryLike | null,
  options?: CipherOptions
): Cipheriv {
  return new Cipheriv(algorithm, key, iv, options);
}

export function createDecipheriv(
  algorithm: string,
  key: BinaryLike | KeyObject,
  iv: BinaryLike | null,
  options?: CipherOptions
): Decipheriv {
  return new Decipheriv(algorithm, key, iv, options);
}

export function createSign(algorithm: string): Sign {
  return new Sign(algorithm);
}

export function createVerify(algorithm: string): Verify {
  return new Verify(algorithm);
}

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

export function createECDH(curveName: string): ECDH {
  return new ECDH(curveName);
}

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

export async function generateKey(type: string, options: GenerateKeyOptions): Promise<KeyObject> {
  return generateKeySync(type, options);
}

export function randomBytes(size: number): Buffer {
  return new Buffer(_crypto.randomBytes(i32(Math.trunc(size))));
}

export function randomFillSync(buffer: Buffer, offset?: number, size?: number): Buffer {
  const off = offset !== undefined ? Math.trunc(offset) : 0;
  const len = size !== undefined ? Math.trunc(size) : buffer.length - off;
  const rnd = _crypto.randomBytes(i32(len));
  for (let i: i32 = 0; i < rnd.length && off + f64(i) < buffer.length; i++) {
    buffer._bytes[i32(off) + i] = rnd[i];
  }
  return buffer;
}

export function randomUUID(): string {
  return _crypto.randomUuid();
}

export function randomInt(min: number, max?: number): number {
  if (max === undefined) {
    return _crypto.randomInt(0, min);
  }
  return _crypto.randomInt(min, max);
}

export function timingSafeEqual(a: Buffer, b: Buffer): boolean {
  return _crypto.timingSafeEqual(a._bytes, b._bytes);
}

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

export function getHashes(): string[] {
  return _crypto.getHashes();
}

export function getCiphers(): string[] {
  return _crypto.getCiphers();
}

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

export default new CryptoModule();
