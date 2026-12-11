import * as _crypto from "host:tsl_std_crypto";
import { Buffer } from "node:buffer";

function toBytes(data: string | Buffer, encoding?: string): u8[] {
  if (data instanceof Buffer) {
    return data._bytes;
  }
  return Buffer.from(data, encoding !== undefined ? encoding : "utf8")._bytes;
}

export class Hash {
  _alg: string;
  _chunks: u8[];
  _finalized: boolean;

  constructor(algorithm: string) {
    this._alg = algorithm;
    this._chunks = [];
    this._finalized = false;
  }

  update(data: string | Buffer, inputEncoding?: string): Hash {
    if (this._finalized) {
      throw new Error("Digest already called");
    }
    const bs = toBytes(data, inputEncoding);
    for (let i: i32 = 0; i < bs.length; i++) {
      this._chunks.push(bs[i]);
    }
    return this;
  }

  copy(): Hash {
    const h = new Hash(this._alg);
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
    const raw = new Buffer(_crypto.hash(this._alg, this._chunks));
    return encoding !== undefined ? raw.toString(encoding) : raw;
  }
}

export class Hmac {
  _alg: string;
  _key: u8[];
  _chunks: u8[];
  _finalized: boolean;

  constructor(algorithm: string, key: string | Buffer) {
    this._alg = algorithm;
    this._key = toBytes(key, "utf8");
    this._chunks = [];
    this._finalized = false;
  }

  update(data: string | Buffer, inputEncoding?: string): Hmac {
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

  constructor(algorithm: string, key: string | Buffer, iv: string | Buffer) {
    this._alg = algorithm;
    this._key = toBytes(key, "utf8");
    this._iv = toBytes(iv, "utf8");
    this._aad = [];
    this._buf = [];
    this._tag = null;
    this._finalized = false;
  }

  setAAD(buffer: Buffer | string): Cipheriv {
    const bs = toBytes(buffer, "utf8");
    for (let i: i32 = 0; i < bs.length; i++) {
      this._aad.push(bs[i]);
    }
    return this;
  }

  update(
    data: string | Buffer,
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
      this._aad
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
      throw new Error("Auth tag not available (call final() first on GCM cipher)");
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

  constructor(algorithm: string, key: string | Buffer, iv: string | Buffer) {
    this._alg = algorithm;
    this._key = toBytes(key, "utf8");
    this._iv = toBytes(iv, "utf8");
    this._aad = [];
    this._tag = [];
    this._buf = [];
    this._finalized = false;
  }

  setAAD(buffer: Buffer | string): Decipheriv {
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
    data: string | Buffer,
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
        this._tag
      )
    );
    return outputEncoding !== undefined ? pt.toString(outputEncoding) : pt;
  }
}

export function createHash(algorithm: string): Hash {
  return new Hash(algorithm);
}

export function createHmac(algorithm: string, key: string | Buffer): Hmac {
  return new Hmac(algorithm, key);
}

export function hash(
  algorithm: string,
  data: string | Buffer,
  outputEncoding?: string
): any {
  const enc = outputEncoding !== undefined ? outputEncoding : "hex";
  const raw = new Buffer(_crypto.hash(algorithm, toBytes(data, "utf8")));
  return enc === "buffer" ? raw : raw.toString(enc);
}

export function createCipheriv(
  algorithm: string,
  key: string | Buffer,
  iv: string | Buffer
): Cipheriv {
  return new Cipheriv(algorithm, key, iv);
}

export function createDecipheriv(
  algorithm: string,
  key: string | Buffer,
  iv: string | Buffer
): Decipheriv {
  return new Decipheriv(algorithm, key, iv);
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

export function getHashes(): string[] {
  return ["md5", "sha1", "sha256", "sha384", "sha512"];
}

export function getCiphers(): string[] {
  return [
    "aes-128-cbc",
    "aes-192-cbc",
    "aes-256-cbc",
    "aes-128-ctr",
    "aes-192-ctr",
    "aes-256-ctr",
    "aes-128-gcm",
    "aes-192-gcm",
    "aes-256-gcm",
  ];
}

class CryptoModule {
  Hash = Hash;
  Hmac = Hmac;
  Cipheriv = Cipheriv;
  Decipheriv = Decipheriv;

  createHash(alg: string): Hash {
    return createHash(alg);
  }
  createHmac(alg: string, key: string | Buffer): Hmac {
    return createHmac(alg, key);
  }
  hash(alg: string, data: string | Buffer, enc?: string): any {
    return hash(alg, data, enc);
  }
  createCipheriv(alg: string, key: string | Buffer, iv: string | Buffer): Cipheriv {
    return createCipheriv(alg, key, iv);
  }
  createDecipheriv(alg: string, key: string | Buffer, iv: string | Buffer): Decipheriv {
    return createDecipheriv(alg, key, iv);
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
  getHashes(): string[] {
    return getHashes();
  }
  getCiphers(): string[] {
    return getCiphers();
  }
}

export default new CryptoModule();
