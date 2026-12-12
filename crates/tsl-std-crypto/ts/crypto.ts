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

function toBytes(data: any, encoding?: string): u8[] {
  if (data === null || data === undefined) {
    return [];
  }
  if (data instanceof Buffer) {
    return data._bytes;
  }
  if (data instanceof KeyObject) {
    return data._bytes;
  }
  if (typeof data === "string") {
    return Buffer.from(data, encoding !== undefined ? encoding : "utf8")._bytes;
  }
  return Buffer.from(String(data), "utf8")._bytes;
}

function extractKeyInput(key: any): { bytes: u8[]; format: string; padding: i32; saltLength: i32; dsaEncoding: string; oaepHash: string; oaepLabel: u8[] } {
  let bytes: u8[] = [];
  let format = "pem";
  let padding: i32 = 0;
  let saltLength: i32 = -2;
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
  } else if (key !== null && key !== undefined) {
    const k: any = key;
    if (k.key !== undefined) {
      if (k.key instanceof KeyObject) {
        bytes = k.key._bytes;
        format = k.key._format;
      } else {
        bytes = toBytes(k.key, "utf8");
      }
    }
    if (k.format !== undefined && k.format !== null) {
      format = String(k.format);
    }
    if (k.padding !== undefined && k.padding !== null) {
      padding = i32(Math.trunc(Number(k.padding)));
    }
    if (k.saltLength !== undefined && k.saltLength !== null) {
      saltLength = i32(Math.trunc(Number(k.saltLength)));
    }
    if (k.dsaEncoding !== undefined && k.dsaEncoding !== null) {
      dsaEncoding = String(k.dsaEncoding);
    }
    if (k.oaepHash !== undefined && k.oaepHash !== null) {
      oaepHash = String(k.oaepHash);
    }
    if (k.oaepLabel !== undefined && k.oaepLabel !== null) {
      oaepLabel = toBytes(k.oaepLabel, "utf8");
    }
  }
  return { bytes, format, padding, saltLength, dsaEncoding, oaepHash, oaepLabel };
}

export class KeyObject {
  type: string;
  asymmetricKeyType: string | undefined;
  symmetricKeySize: number | undefined;
  asymmetricKeyDetails: any;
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
      this.symmetricKeySize = bytes.length;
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

  export(options?: any): any {
    if (this.type === "secret") {
      return new Buffer(this._bytes);
    }
    let outType = this.type === "private" ? "pkcs8" : "spki";
    let outFormat = "pem";
    if (options !== undefined && options !== null) {
      if (options.type !== undefined) {
        outType = String(options.type);
      }
      if (options.format !== undefined) {
        outFormat = String(options.format);
      }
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

export function createSecretKey(key: any, encoding?: string): KeyObject {
  const bytes = toBytes(key, encoding);
  return new KeyObject("secret", bytes, "raw");
}

export function createPrivateKey(key: any): KeyObject {
  if (key instanceof KeyObject) {
    if (key.type !== "private") {
      throw new TypeError("KeyObject is not a private key");
    }
    return key;
  }
  const info = extractKeyInput(key);
  return makeKeyObjectFromBytes(info.bytes, true, info.format);
}

export function createPublicKey(key: any): KeyObject {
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

  constructor(algorithm: string, options?: any) {
    this._alg = algorithm;
    this._chunks = [];
    this._finalized = false;
    this._outputLength = -1;
    if (options !== undefined && options !== null && options.outputLength !== undefined) {
      this._outputLength = i32(Math.trunc(Number(options.outputLength)));
    }
  }

  update(data: any, inputEncoding?: string): Hash {
    if (this._finalized) {
      throw new Error("Digest already called");
    }
    const bs = toBytes(data, inputEncoding);
    for (let i: i32 = 0; i < bs.length; i++) {
      this._chunks.push(bs[i]);
    }
    return this;
  }

  copy(options?: any): Hash {
    const h = new Hash(this._alg, options);
    if (options === undefined || options === null || options.outputLength === undefined) {
      h._outputLength = this._outputLength;
    }
    for (let i: i32 = 0; i < this._chunks.length; i++) {
      h._chunks.push(this._chunks[i]);
    }
    return h;
  }

  digest(encoding?: string): any {
    if (this._finalized) {
      throw new Error("Digest already called");
    }
    this._finalized = true;
    const raw = new Buffer(_crypto.hash(this._alg, this._chunks, this._outputLength));
    return encoding !== undefined ? raw.toString(encoding) : raw;
  }
}

export class Hmac {
  _alg: string;
  _key: u8[];
  _chunks: u8[];
  _finalized: boolean;

  constructor(algorithm: string, key: any) {
    this._alg = algorithm;
    this._key = toBytes(key, "utf8");
    this._chunks = [];
    this._finalized = false;
  }

  update(data: any, inputEncoding?: string): Hmac {
    if (this._finalized) {
      throw new Error("Digest already called");
    }
    const bs = toBytes(data, inputEncoding);
    for (let i: i32 = 0; i < bs.length; i++) {
      this._chunks.push(bs[i]);
    }
    return this;
  }

  digest(encoding?: string): any {
    if (this._finalized) {
      throw new Error("Digest already called");
    }
    this._finalized = true;
    const raw = new Buffer(_crypto.hmac(this._alg, this._key, this._chunks));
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

  constructor(algorithm: string, key: any, iv: any, options?: any) {
    this._alg = algorithm;
    this._key = toBytes(key, "utf8");
    this._iv = toBytes(iv, "utf8");
    this._aad = [];
    this._buf = [];
    this._tag = null;
    this._finalized = false;
    this._autoPadding = true;
    this._authTagLength = 0;
    if (options !== undefined && options !== null && options.authTagLength !== undefined) {
      this._authTagLength = i32(Math.trunc(Number(options.authTagLength)));
    }
  }

  setAutoPadding(autoPadding?: boolean): Cipheriv {
    this._autoPadding = autoPadding !== undefined ? autoPadding : true;
    return this;
  }

  setAAD(buffer: any, _options?: any): Cipheriv {
    const bs = toBytes(buffer, "utf8");
    for (let i: i32 = 0; i < bs.length; i++) {
      this._aad.push(bs[i]);
    }
    return this;
  }

  update(
    data: any,
    inputEncoding?: string,
    outputEncoding?: string
  ): any {
    if (this._finalized) {
      throw new Error("Cipher already finalized");
    }
    const bs = toBytes(data, inputEncoding);
    for (let i: i32 = 0; i < bs.length; i++) {
      this._buf.push(bs[i]);
    }
    const empty = Buffer.alloc(0);
    return outputEncoding !== undefined ? empty.toString(outputEncoding) : empty;
  }

  final(outputEncoding?: string): any {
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
    const out = new Buffer(ct);
    return outputEncoding !== undefined ? out.toString(outputEncoding) : out;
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

  constructor(algorithm: string, key: any, iv: any, _options?: any) {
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

  setAAD(buffer: any, _options?: any): Decipheriv {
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

  update(
    data: any,
    inputEncoding?: string,
    outputEncoding?: string
  ): any {
    if (this._finalized) {
      throw new Error("Decipher already finalized");
    }
    const bs = toBytes(data, inputEncoding);
    for (let i: i32 = 0; i < bs.length; i++) {
      this._buf.push(bs[i]);
    }
    const empty = Buffer.alloc(0);
    return outputEncoding !== undefined ? empty.toString(outputEncoding) : empty;
  }

  final(outputEncoding?: string): any {
    if (this._finalized) {
      throw new Error("Decipher already finalized");
    }
    this._finalized = true;
    const pt = new Buffer(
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
    return outputEncoding !== undefined ? pt.toString(outputEncoding) : pt;
  }
}

export class Sign {
  _alg: string;
  _buf: u8[];

  constructor(algorithm: string) {
    this._alg = algorithm;
    this._buf = [];
  }

  update(data: any, inputEncoding?: string): Sign {
    const bs = toBytes(data, inputEncoding);
    for (let i: i32 = 0; i < bs.length; i++) {
      this._buf.push(bs[i]);
    }
    return this;
  }

  sign(privateKey: any, outputEncoding?: string): any {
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

  update(data: any, inputEncoding?: string): Verify {
    const bs = toBytes(data, inputEncoding);
    for (let i: i32 = 0; i < bs.length; i++) {
      this._buf.push(bs[i]);
    }
    return this;
  }

  verify(publicKey: any, signature: any, signatureEncoding?: string): boolean {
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

  generateKeys(encoding?: string, format?: string): any {
    const compressed = format === "compressed";
    const buf = new Buffer(_crypto.ecdhGenerateKeys(this._id, compressed));
    return encoding !== undefined ? buf.toString(encoding) : buf;
  }

  getPublicKey(encoding?: string, format?: string): any {
    const compressed = format === "compressed";
    const buf = new Buffer(_crypto.ecdhGetPublicKey(this._id, compressed));
    return encoding !== undefined ? buf.toString(encoding) : buf;
  }

  getPrivateKey(encoding?: string): any {
    const buf = new Buffer(_crypto.ecdhGetPrivateKey(this._id));
    return encoding !== undefined ? buf.toString(encoding) : buf;
  }

  setPrivateKey(privateKey: any, encoding?: string): void {
    _crypto.ecdhSetPrivateKey(this._id, toBytes(privateKey, encoding));
  }

  computeSecret(
    otherPublicKey: any,
    inputEncoding?: string,
    outputEncoding?: string
  ): any {
    const secret = new Buffer(
      _crypto.ecdhComputeSecret(this._id, toBytes(otherPublicKey, inputEncoding))
    );
    return outputEncoding !== undefined ? secret.toString(outputEncoding) : secret;
  }
}

export function createHash(algorithm: string, options?: any): Hash {
  return new Hash(algorithm, options);
}

export function createHmac(algorithm: string, key: any): Hmac {
  return new Hmac(algorithm, key);
}

export function hash(
  algorithm: string,
  data: any,
  outputEncoding?: string
): any {
  const enc = outputEncoding !== undefined ? outputEncoding : "hex";
  const raw = new Buffer(_crypto.hash(algorithm, toBytes(data, "utf8"), -1));
  return enc === "buffer" ? raw : raw.toString(enc);
}

export function createCipheriv(
  algorithm: string,
  key: any,
  iv: any,
  options?: any
): Cipheriv {
  return new Cipheriv(algorithm, key, iv, options);
}

export function createDecipheriv(
  algorithm: string,
  key: any,
  iv: any,
  options?: any
): Decipheriv {
  return new Decipheriv(algorithm, key, iv, options);
}

export function createSign(algorithm: string): Sign {
  return new Sign(algorithm);
}

export function createVerify(algorithm: string): Verify {
  return new Verify(algorithm);
}

export function sign(algorithm: string | null | undefined, data: any, key: any): Buffer {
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
  data: any,
  key: any,
  signature: any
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

export function publicEncrypt(key: any, buffer: any): Buffer {
  const k = extractKeyInput(key);
  const pad = k.padding === 0 ? constants.RSA_PKCS1_OAEP_PADDING : k.padding;
  return new Buffer(
    _crypto.publicEncrypt(
      k.bytes,
      k.format,
      toBytes(buffer, "utf8"),
      i32(pad),
      k.oaepHash,
      k.oaepLabel
    )
  );
}

export function privateDecrypt(key: any, buffer: any): Buffer {
  const k = extractKeyInput(key);
  const pad = k.padding === 0 ? constants.RSA_PKCS1_OAEP_PADDING : k.padding;
  return new Buffer(
    _crypto.privateDecrypt(
      k.bytes,
      k.format,
      toBytes(buffer, "utf8"),
      i32(pad),
      k.oaepHash,
      k.oaepLabel
    )
  );
}

export function createECDH(curveName: string): ECDH {
  return new ECDH(curveName);
}

export function diffieHellman(options: any): Buffer {
  const privK = extractKeyInput(options.privateKey);
  const pubK = extractKeyInput(options.publicKey);
  return new Buffer(
    _crypto.diffieHellman(privK.bytes, privK.format, pubK.bytes, pubK.format)
  );
}

function unpackKeyPair(
  packed: u8[],
  pubEncoding: any,
  privEncoding: any
): { publicKey: any; privateKey: any } {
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

  let publicKey: any;
  if (pubEncoding !== undefined && pubEncoding !== null) {
    const fmt = pubEncoding.format !== undefined ? String(pubEncoding.format) : "pem";
    publicKey = fmt === "der" ? new Buffer(pubBytes) : new Buffer(pubBytes).toString("utf8");
  } else {
    publicKey = makeKeyObjectFromBytes(pubBytes, false, "pem");
  }

  let privateKey: any;
  if (privEncoding !== undefined && privEncoding !== null) {
    const fmt = privEncoding.format !== undefined ? String(privEncoding.format) : "pem";
    privateKey = fmt === "der" ? new Buffer(privBytes) : new Buffer(privBytes).toString("utf8");
  } else {
    privateKey = makeKeyObjectFromBytes(privBytes, true, "pem");
  }

  return { publicKey, privateKey };
}

export function generateKeyPairSync(type: string, options?: any): { publicKey: any; privateKey: any } {
  let modLen: i32 = 2048;
  let curve = "";
  let pubType = "spki";
  let pubFormat = "pem";
  let privType = "pkcs8";
  let privFormat = "pem";
  let pubEnc: any = undefined;
  let privEnc: any = undefined;

  if (options !== undefined && options !== null) {
    if (options.modulusLength !== undefined) {
      modLen = i32(Math.trunc(Number(options.modulusLength)));
    }
    if (options.namedCurve !== undefined) {
      curve = String(options.namedCurve);
    }
    if (options.publicKeyEncoding !== undefined && options.publicKeyEncoding !== null) {
      pubEnc = options.publicKeyEncoding;
      if (pubEnc.type !== undefined) pubType = String(pubEnc.type);
      if (pubEnc.format !== undefined) pubFormat = String(pubEnc.format);
    }
    if (options.privateKeyEncoding !== undefined && options.privateKeyEncoding !== null) {
      privEnc = options.privateKeyEncoding;
      if (privEnc.type !== undefined) privType = String(privEnc.type);
      if (privEnc.format !== undefined) privFormat = String(privEnc.format);
    }
  }

  const packed = _crypto.generateKeyPairSync(
    type,
    modLen,
    curve,
    pubType,
    pubFormat,
    privType,
    privFormat
  );
  return unpackKeyPair(packed, pubEnc, privEnc);
}

export async function generateKeyPair(
  type: string,
  options?: any
): Promise<{ publicKey: any; privateKey: any }> {
  let modLen: i32 = 2048;
  let curve = "";
  let pubType = "spki";
  let pubFormat = "pem";
  let privType = "pkcs8";
  let privFormat = "pem";
  let pubEnc: any = undefined;
  let privEnc: any = undefined;

  if (options !== undefined && options !== null) {
    if (options.modulusLength !== undefined) {
      modLen = i32(Math.trunc(Number(options.modulusLength)));
    }
    if (options.namedCurve !== undefined) {
      curve = String(options.namedCurve);
    }
    if (options.publicKeyEncoding !== undefined && options.publicKeyEncoding !== null) {
      pubEnc = options.publicKeyEncoding;
      if (pubEnc.type !== undefined) pubType = String(pubEnc.type);
      if (pubEnc.format !== undefined) pubFormat = String(pubEnc.format);
    }
    if (options.privateKeyEncoding !== undefined && options.privateKeyEncoding !== null) {
      privEnc = options.privateKeyEncoding;
      if (privEnc.type !== undefined) privType = String(privEnc.type);
      if (privEnc.format !== undefined) privFormat = String(privEnc.format);
    }
  }

  const packed = await _crypto.generateKeyPairAsync(
    type,
    modLen,
    curve,
    pubType,
    pubFormat,
    privType,
    privFormat
  );
  return unpackKeyPair(packed, pubEnc, privEnc);
}

export function generateKeySync(type: string, options: any): KeyObject {
  const bits = Math.trunc(Number(options.length));
  if (type === "aes" && bits !== 128 && bits !== 192 && bits !== 256) {
    throw new RangeError("AES key length must be 128, 192, or 256 bits");
  }
  if (bits <= 0 || bits % 8 !== 0) {
    throw new RangeError("Key length must be a positive multiple of 8 bits");
  }
  return createSecretKey(randomBytes(bits / 8));
}

export async function generateKey(type: string, options: any): Promise<KeyObject> {
  return generateKeySync(type, options);
}

export function randomBytes(size: number): Buffer {
  return new Buffer(_crypto.randomBytes(i32(Math.trunc(size))));
}

export function randomFillSync(
  buffer: Buffer,
  offset?: number,
  size?: number
): Buffer {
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
  password: string | Buffer,
  salt: string | Buffer,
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
  password: string | Buffer,
  salt: string | Buffer,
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
  ikm: string | Buffer,
  salt: string | Buffer,
  info: string | Buffer,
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
  ikm: string | Buffer,
  salt: string | Buffer,
  info: string | Buffer,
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

export function scryptSync(
  password: string | Buffer,
  salt: string | Buffer,
  keylen: number,
  options?: any
): Buffer {
  let n = 16384;
  let r: i32 = 8;
  let p: i32 = 1;
  let maxmem = 32 * 1024 * 1024;
  if (options !== undefined && options !== null) {
    if (options.N !== undefined) n = Number(options.N);
    if (options.cost !== undefined) n = Number(options.cost);
    if (options.r !== undefined) r = i32(Math.trunc(Number(options.r)));
    if (options.blockSize !== undefined) r = i32(Math.trunc(Number(options.blockSize)));
    if (options.p !== undefined) p = i32(Math.trunc(Number(options.p)));
    if (options.parallelization !== undefined) p = i32(Math.trunc(Number(options.parallelization)));
    if (options.maxmem !== undefined) maxmem = Number(options.maxmem);
  }
  return new Buffer(
    _crypto.scryptSync(
      toBytes(password, "utf8"),
      toBytes(salt, "utf8"),
      i32(Math.trunc(keylen)),
      n,
      r,
      p,
      maxmem
    )
  );
}

export async function scrypt(
  password: string | Buffer,
  salt: string | Buffer,
  keylen: number,
  options?: any
): Promise<Buffer> {
  let n = 16384;
  let r: i32 = 8;
  let p: i32 = 1;
  let maxmem = 32 * 1024 * 1024;
  if (options !== undefined && options !== null) {
    if (options.N !== undefined) n = Number(options.N);
    if (options.cost !== undefined) n = Number(options.cost);
    if (options.r !== undefined) r = i32(Math.trunc(Number(options.r)));
    if (options.blockSize !== undefined) r = i32(Math.trunc(Number(options.blockSize)));
    if (options.p !== undefined) p = i32(Math.trunc(Number(options.p)));
    if (options.parallelization !== undefined) p = i32(Math.trunc(Number(options.parallelization)));
    if (options.maxmem !== undefined) maxmem = Number(options.maxmem);
  }
  const out = await _crypto.scryptAsync(
    toBytes(password, "utf8"),
    toBytes(salt, "utf8"),
    i32(Math.trunc(keylen)),
    n,
    r,
    p,
    maxmem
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
  constants = constants;
  Hash = Hash;
  Hmac = Hmac;
  Cipheriv = Cipheriv;
  Decipheriv = Decipheriv;
  Sign = Sign;
  Verify = Verify;
  KeyObject = KeyObject;
  ECDH = ECDH;

  createHash(alg: string, options?: any): Hash {
    return createHash(alg, options);
  }
  createHmac(alg: string, key: any): Hmac {
    return createHmac(alg, key);
  }
  hash(alg: string, data: any, enc?: string): any {
    return hash(alg, data, enc);
  }
  createCipheriv(alg: string, key: any, iv: any, options?: any): Cipheriv {
    return createCipheriv(alg, key, iv, options);
  }
  createDecipheriv(alg: string, key: any, iv: any, options?: any): Decipheriv {
    return createDecipheriv(alg, key, iv, options);
  }
  createSign(alg: string): Sign {
    return createSign(alg);
  }
  createVerify(alg: string): Verify {
    return createVerify(alg);
  }
  sign(alg: string | null | undefined, data: any, key: any): Buffer {
    return sign(alg, data, key);
  }
  verify(alg: string | null | undefined, data: any, key: any, sig: any): boolean {
    return verify(alg, data, key, sig);
  }
  createPublicKey(key: any): KeyObject {
    return createPublicKey(key);
  }
  createPrivateKey(key: any): KeyObject {
    return createPrivateKey(key);
  }
  createSecretKey(key: any, enc?: string): KeyObject {
    return createSecretKey(key, enc);
  }
  generateKeyPairSync(type: string, options?: any): { publicKey: any; privateKey: any } {
    return generateKeyPairSync(type, options);
  }
  generateKeyPair(type: string, options?: any): Promise<{ publicKey: any; privateKey: any }> {
    return generateKeyPair(type, options);
  }
  generateKeySync(type: string, options: any): KeyObject {
    return generateKeySync(type, options);
  }
  generateKey(type: string, options: any): Promise<KeyObject> {
    return generateKey(type, options);
  }
  publicEncrypt(key: any, buffer: any): Buffer {
    return publicEncrypt(key, buffer);
  }
  privateDecrypt(key: any, buffer: any): Buffer {
    return privateDecrypt(key, buffer);
  }
  createECDH(curve: string): ECDH {
    return createECDH(curve);
  }
  diffieHellman(options: any): Buffer {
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
  pbkdf2Sync(p: string | Buffer, s: string | Buffer, it: number, kl: number, d: string): Buffer {
    return pbkdf2Sync(p, s, it, kl, d);
  }
  pbkdf2(p: string | Buffer, s: string | Buffer, it: number, kl: number, d: string): Promise<Buffer> {
    return pbkdf2(p, s, it, kl, d);
  }
  hkdfSync(d: string, ikm: string | Buffer, salt: string | Buffer, info: string | Buffer, kl: number): Buffer {
    return hkdfSync(d, ikm, salt, info, kl);
  }
  hkdf(d: string, ikm: string | Buffer, salt: string | Buffer, info: string | Buffer, kl: number): Promise<Buffer> {
    return hkdf(d, ikm, salt, info, kl);
  }
  scryptSync(p: string | Buffer, s: string | Buffer, kl: number, opts?: any): Buffer {
    return scryptSync(p, s, kl, opts);
  }
  scrypt(p: string | Buffer, s: string | Buffer, kl: number, opts?: any): Promise<Buffer> {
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
