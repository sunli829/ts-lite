import * as _core from "host:tsl_std_core";

export const kMaxLength: number = 2147483647;
export const INSPECT_MAX_BYTES: number = 50;

export function atob(data: string): string {
  return _core.atob(data);
}

export function btoa(data: string): string {
  return _core.btoa(data);
}

function clampIndex(idx: number, len: number): number {
  let n = Math.trunc(idx);
  if (n < 0) n = len + n;
  if (n < 0) n = 0;
  if (n > len) n = len;
  return n;
}

function checkRange(offset: number, size: number, len: number): void {
  const o = Math.trunc(offset);
  if (o < 0 || o + size > len) {
    throw new RangeError(
      `Attempt to access memory outside buffer bounds (offset=${o}, size=${size}, length=${len})`
    );
  }
}

export class Buffer {
  _bytes: u8[];
  length: number;
  byteLength: number;

  constructor(bytes: u8[]) {
    this._bytes = bytes;
    this.length = f64(bytes.length);
    this.byteLength = f64(bytes.length);
  }

  get byteOffset(): number {
    return 0;
  }

  /** Returns a copy of the underlying `u8[]` bytes. */
  toBytes(): u8[] {
    const out: u8[] = [];
    for (let i: i32 = 0; i < this._bytes.length; i++) {
      out.push(this._bytes[i]);
    }
    return out;
  }

  at(index: number): number | undefined {
    let idx = Math.trunc(index);
    const len = f64(this._bytes.length);
    if (idx < 0) idx = len + idx;
    if (idx < 0 || idx >= len) return undefined;
    return f64(this._bytes[i32(idx)]);
  }

  get(index: number): number {
    const idx = Math.trunc(index);
    checkRange(idx, 1, f64(this._bytes.length));
    return f64(this._bytes[i32(idx)]);
  }

  set(index: number, value: number): void {
    const idx = Math.trunc(index);
    checkRange(idx, 1, f64(this._bytes.length));
    this._bytes[i32(idx)] = u8(Math.trunc(value) & 0xff);
  }

  static fromBytes(bytes: u8[]): Buffer {
    const copy: u8[] = [];
    for (let i: i32 = 0; i < bytes.length; i++) {
      copy.push(bytes[i]);
    }
    return new Buffer(copy);
  }

  static from(
    value: string | Buffer | number[] | u8[],
    encoding?: string
  ): Buffer {
    if (typeof value === "string") {
      const enc = encoding !== undefined ? encoding : "utf8";
      return new Buffer(_core.strToBytes(value, enc));
    }
    if (value instanceof Buffer) {
      return Buffer.fromBytes(value._bytes);
    }
    const raw: any = value;
    const out: u8[] = [];
    const n: number = raw.length;
    for (let i = 0; i < n; i++) {
      const item: number = raw[i];
      out.push(u8(Math.trunc(item) & 0xff));
    }
    return new Buffer(out);
  }

  static alloc(
    size: number,
    fill?: string | Buffer | number,
    encoding?: string
  ): Buffer {
    const n = Math.trunc(size);
    if (n < 0) {
      throw new RangeError(
        `The value of "size" is out of range. Received ${size}`
      );
    }
    const bytes: u8[] = [];
    for (let i = 0; i < n; i++) {
      bytes.push(u8(0));
    }
    const buf = new Buffer(bytes);
    if (fill !== undefined && n > 0) {
      buf.fill(fill, 0, n, encoding);
    }
    return buf;
  }

  static allocUnsafe(size: number): Buffer {
    return Buffer.alloc(size);
  }

  static allocUnsafeSlow(size: number): Buffer {
    return Buffer.alloc(size);
  }

  static byteLength(value: string | Buffer, encoding?: string): number {
    if (value instanceof Buffer) {
      return value.length;
    }
    const enc = encoding !== undefined ? encoding : "utf8";
    return f64(_core.byteLength(value, enc));
  }

  static isBuffer(obj: any): boolean {
    return obj instanceof Buffer;
  }

  static isEncoding(encoding: string): boolean {
    return _core.isEncoding(encoding);
  }

  static concat(list: Buffer[], totalLength?: number): Buffer {
    let total = 0;
    if (totalLength !== undefined) {
      total = Math.trunc(totalLength);
      if (total < 0) {
        throw new RangeError("totalLength must be >= 0");
      }
    } else {
      for (let i = 0; i < list.length; i++) {
        total += list[i].length;
      }
    }
    const out: u8[] = [];
    let written = 0;
    for (let i = 0; i < list.length && written < total; i++) {
      const b = list[i]._bytes;
      for (let j: i32 = 0; j < b.length && written < total; j++) {
        out.push(b[j]);
        written++;
      }
    }
    while (written < total) {
      out.push(u8(0));
      written++;
    }
    return new Buffer(out);
  }

  static compare(a: Buffer, b: Buffer): number {
    return a.compare(b);
  }

  toString(encoding?: string, start?: number, end?: number): string {
    const enc = encoding !== undefined ? encoding : "utf8";
    const len = f64(this._bytes.length);
    const s = start !== undefined ? clampIndex(start, len) : 0;
    const e = end !== undefined ? clampIndex(end, len) : len;
    if (s >= e) return "";
    if (s === 0 && e === len) {
      return _core.bytesToStr(this._bytes, enc);
    }
    const slice: u8[] = [];
    for (let i = i32(s); i < i32(e); i++) {
      slice.push(this._bytes[i]);
    }
    return _core.bytesToStr(slice, enc);
  }

  subarray(start?: number, end?: number): Buffer {
    const len = f64(this._bytes.length);
    const s = start !== undefined ? clampIndex(start, len) : 0;
    const e = end !== undefined ? clampIndex(end, len) : len;
    const out: u8[] = [];
    for (let i = i32(s); i < i32(e); i++) {
      out.push(this._bytes[i]);
    }
    return new Buffer(out);
  }

  slice(start?: number, end?: number): Buffer {
    return this.subarray(start, end);
  }

  copy(
    target: Buffer,
    targetStart?: number,
    sourceStart?: number,
    sourceEnd?: number
  ): number {
    const tStart = targetStart !== undefined ? Math.max(0, Math.trunc(targetStart)) : 0;
    const sStart = sourceStart !== undefined ? Math.max(0, Math.trunc(sourceStart)) : 0;
    const sLen = f64(this._bytes.length);
    const sEnd = sourceEnd !== undefined ? Math.min(sLen, Math.trunc(sourceEnd)) : sLen;
    const tLen = f64(target._bytes.length);
    if (tStart >= tLen || sStart >= sEnd || sStart >= sLen) return 0;
    const count = Math.min(sEnd - sStart, tLen - tStart);
    // Copy via temporary array to safely handle overlapping self-copy.
    const tmp: u8[] = [];
    for (let i = 0; i < count; i++) {
      tmp.push(this._bytes[i32(sStart + i)]);
    }
    for (let i = 0; i < count; i++) {
      target._bytes[i32(tStart + i)] = tmp[i32(i)];
    }
    return count;
  }

  fill(
    value: string | Buffer | number,
    offset?: number,
    end?: number,
    encoding?: string
  ): Buffer {
    const len = f64(this._bytes.length);
    const s = offset !== undefined ? clampIndex(offset, len) : 0;
    const e = end !== undefined ? clampIndex(end, len) : len;
    if (s >= e) return this;
    if (typeof value === "number") {
      const byte = u8(Math.trunc(value) & 0xff);
      for (let i = i32(s); i < i32(e); i++) {
        this._bytes[i] = byte;
      }
      return this;
    }
    const pat: u8[] =
      value instanceof Buffer
        ? value._bytes
        : _core.strToBytes(value, encoding !== undefined ? encoding : "utf8");
    if (pat.length === 0) {
      for (let i = i32(s); i < i32(e); i++) {
        this._bytes[i] = u8(0);
      }
      return this;
    }
    let p: i32 = 0;
    for (let i = i32(s); i < i32(e); i++) {
      this._bytes[i] = pat[p];
      p++;
      if (p >= pat.length) p = 0;
    }
    return this;
  }

  write(
    str: string,
    offset?: number,
    length?: number,
    encoding?: string
  ): number {
    const len = f64(this._bytes.length);
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    if (off < 0 || off > len) {
      throw new RangeError("offset out of range");
    }
    const maxLen =
      length !== undefined
        ? Math.min(Math.max(0, Math.trunc(length)), len - off)
        : len - off;
    const enc = encoding !== undefined ? encoding : "utf8";
    const src = _core.strToBytes(str, enc);
    const n = Math.min(f64(src.length), maxLen);
    for (let i = 0; i < n; i++) {
      this._bytes[i32(off + i)] = src[i32(i)];
    }
    return n;
  }

  equals(other: Buffer): boolean {
    if (this._bytes.length !== other._bytes.length) return false;
    for (let i: i32 = 0; i < this._bytes.length; i++) {
      if (this._bytes[i] !== other._bytes[i]) return false;
    }
    return true;
  }

  compare(
    target: Buffer,
    targetStart?: number,
    targetEnd?: number,
    sourceStart?: number,
    sourceEnd?: number
  ): number {
    const tLen = f64(target._bytes.length);
    const sLen = f64(this._bytes.length);
    const ts = targetStart !== undefined ? clampIndex(targetStart, tLen) : 0;
    const te = targetEnd !== undefined ? clampIndex(targetEnd, tLen) : tLen;
    const ss = sourceStart !== undefined ? clampIndex(sourceStart, sLen) : 0;
    const se = sourceEnd !== undefined ? clampIndex(sourceEnd, sLen) : sLen;
    const aLen = Math.max(0, se - ss);
    const bLen = Math.max(0, te - ts);
    const minLen = Math.min(aLen, bLen);
    for (let i = 0; i < minLen; i++) {
      const av = f64(this._bytes[i32(ss + i)]);
      const bv = f64(target._bytes[i32(ts + i)]);
      if (av < bv) return -1;
      if (av > bv) return 1;
    }
    if (aLen < bLen) return -1;
    if (aLen > bLen) return 1;
    return 0;
  }

  indexOf(
    value: string | Buffer | number,
    byteOffset?: number,
    encoding?: string
  ): number {
    const len = f64(this._bytes.length);
    let start = byteOffset !== undefined ? Math.trunc(byteOffset) : 0;
    if (start < 0) start = Math.max(0, len + start);
    if (start > len) return -1;
    let needle: u8[];
    if (typeof value === "number") {
      needle = [u8(Math.trunc(value) & 0xff)];
    } else if (value instanceof Buffer) {
      needle = value._bytes;
    } else {
      needle = _core.strToBytes(
        value,
        encoding !== undefined ? encoding : "utf8"
      );
    }
    const nLen = f64(needle.length);
    if (nLen === 0) return start <= len ? start : len;
    if (nLen > len) return -1;
    for (let i = start; i <= len - nLen; i++) {
      let ok = true;
      for (let j = 0; j < nLen; j++) {
        if (this._bytes[i32(i + j)] !== needle[i32(j)]) {
          ok = false;
          break;
        }
      }
      if (ok) return i;
    }
    return -1;
  }

  lastIndexOf(
    value: string | Buffer | number,
    byteOffset?: number,
    encoding?: string
  ): number {
    const len = f64(this._bytes.length);
    let needle: u8[];
    if (typeof value === "number") {
      needle = [u8(Math.trunc(value) & 0xff)];
    } else if (value instanceof Buffer) {
      needle = value._bytes;
    } else {
      needle = _core.strToBytes(
        value,
        encoding !== undefined ? encoding : "utf8"
      );
    }
    const nLen = f64(needle.length);
    let start = byteOffset !== undefined ? Math.trunc(byteOffset) : len;
    if (start < 0) start = len + start;
    if (start < 0) return -1;
    if (nLen === 0) return Math.min(start, len);
    const maxI = Math.min(start, len - nLen);
    for (let i = maxI; i >= 0; i--) {
      let ok = true;
      for (let j = 0; j < nLen; j++) {
        if (this._bytes[i32(i + j)] !== needle[i32(j)]) {
          ok = false;
          break;
        }
      }
      if (ok) return i;
    }
    return -1;
  }

  includes(
    value: string | Buffer | number,
    byteOffset?: number,
    encoding?: string
  ): boolean {
    return this.indexOf(value, byteOffset, encoding) !== -1;
  }

  readUInt8(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 1, f64(this._bytes.length));
    return f64(this._bytes[i32(off)]);
  }

  readUint8(offset?: number): number {
    return this.readUInt8(offset);
  }

  readInt8(offset?: number): number {
    const v = this.readUInt8(offset);
    return v >= 128 ? v - 256 : v;
  }

  readUInt16LE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 2, f64(this._bytes.length));
    return f64(this._bytes[i32(off)]) + f64(this._bytes[i32(off + 1)]) * 256;
  }

  readUint16LE(offset?: number): number {
    return this.readUInt16LE(offset);
  }

  readUInt16BE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 2, f64(this._bytes.length));
    return f64(this._bytes[i32(off)]) * 256 + f64(this._bytes[i32(off + 1)]);
  }

  readUint16BE(offset?: number): number {
    return this.readUInt16BE(offset);
  }

  readInt16LE(offset?: number): number {
    const v = this.readUInt16LE(offset);
    return v >= 32768 ? v - 65536 : v;
  }

  readInt16BE(offset?: number): number {
    const v = this.readUInt16BE(offset);
    return v >= 32768 ? v - 65536 : v;
  }

  readUInt32LE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    return (
      f64(this._bytes[i32(off)]) +
      f64(this._bytes[i32(off + 1)]) * 256 +
      f64(this._bytes[i32(off + 2)]) * 65536 +
      f64(this._bytes[i32(off + 3)]) * 16777216
    );
  }

  readUint32LE(offset?: number): number {
    return this.readUInt32LE(offset);
  }

  readUInt32BE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    return (
      f64(this._bytes[i32(off)]) * 16777216 +
      f64(this._bytes[i32(off + 1)]) * 65536 +
      f64(this._bytes[i32(off + 2)]) * 256 +
      f64(this._bytes[i32(off + 3)])
    );
  }

  readUint32BE(offset?: number): number {
    return this.readUInt32BE(offset);
  }

  readInt32LE(offset?: number): number {
    const v = this.readUInt32LE(offset);
    return v >= 2147483648 ? v - 4294967296 : v;
  }

  readInt32BE(offset?: number): number {
    const v = this.readUInt32BE(offset);
    return v >= 2147483648 ? v - 4294967296 : v;
  }

  readFloatLE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    return _core.bytesToF32(this._bytes, i32(off), true);
  }

  readFloatBE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    return _core.bytesToF32(this._bytes, i32(off), false);
  }

  readDoubleLE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    return _core.bytesToF64(this._bytes, i32(off), true);
  }

  readDoubleBE(offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    return _core.bytesToF64(this._bytes, i32(off), false);
  }

  writeUInt8(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 1, f64(this._bytes.length));
    this._bytes[i32(off)] = u8(Math.trunc(value) & 0xff);
    return off + 1;
  }

  writeUint8(value: number, offset?: number): number {
    return this.writeUInt8(value, offset);
  }

  writeInt8(value: number, offset?: number): number {
    return this.writeUInt8(value, offset);
  }

  writeUInt16LE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 2, f64(this._bytes.length));
    const v = Math.trunc(value);
    this._bytes[i32(off)] = u8(v & 0xff);
    this._bytes[i32(off + 1)] = u8((v >> 8) & 0xff);
    return off + 2;
  }

  writeUint16LE(value: number, offset?: number): number {
    return this.writeUInt16LE(value, offset);
  }

  writeUInt16BE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 2, f64(this._bytes.length));
    const v = Math.trunc(value);
    this._bytes[i32(off)] = u8((v >> 8) & 0xff);
    this._bytes[i32(off + 1)] = u8(v & 0xff);
    return off + 2;
  }

  writeUint16BE(value: number, offset?: number): number {
    return this.writeUInt16BE(value, offset);
  }

  writeInt16LE(value: number, offset?: number): number {
    return this.writeUInt16LE(value, offset);
  }

  writeInt16BE(value: number, offset?: number): number {
    return this.writeUInt16BE(value, offset);
  }

  writeUInt32LE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    const v = Math.trunc(value) >>> 0;
    this._bytes[i32(off)] = u8(v & 0xff);
    this._bytes[i32(off + 1)] = u8((v >>> 8) & 0xff);
    this._bytes[i32(off + 2)] = u8((v >>> 16) & 0xff);
    this._bytes[i32(off + 3)] = u8((v >>> 24) & 0xff);
    return off + 4;
  }

  writeUint32LE(value: number, offset?: number): number {
    return this.writeUInt32LE(value, offset);
  }

  writeUInt32BE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    const v = Math.trunc(value) >>> 0;
    this._bytes[i32(off)] = u8((v >>> 24) & 0xff);
    this._bytes[i32(off + 1)] = u8((v >>> 16) & 0xff);
    this._bytes[i32(off + 2)] = u8((v >>> 8) & 0xff);
    this._bytes[i32(off + 3)] = u8(v & 0xff);
    return off + 4;
  }

  writeUint32BE(value: number, offset?: number): number {
    return this.writeUInt32BE(value, offset);
  }

  writeInt32LE(value: number, offset?: number): number {
    return this.writeUInt32LE(value, offset);
  }

  writeInt32BE(value: number, offset?: number): number {
    return this.writeUInt32BE(value, offset);
  }

  writeFloatLE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    const bs = _core.f32ToBytes(value, true);
    for (let i: i32 = 0; i < 4; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 4;
  }

  writeFloatBE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 4, f64(this._bytes.length));
    const bs = _core.f32ToBytes(value, false);
    for (let i: i32 = 0; i < 4; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 4;
  }

  writeDoubleLE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    const bs = _core.f64ToBytes(value, true);
    for (let i: i32 = 0; i < 8; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 8;
  }

  writeDoubleBE(value: number, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    const bs = _core.f64ToBytes(value, false);
    for (let i: i32 = 0; i < 8; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 8;
  }

  readBigInt64LE(offset?: number): bigint {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    return BigInt(_core.bytesToBigint64Str(this._bytes, i32(off), true, true));
  }

  readBigInt64BE(offset?: number): bigint {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    return BigInt(_core.bytesToBigint64Str(this._bytes, i32(off), false, true));
  }

  readBigUInt64LE(offset?: number): bigint {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    return BigInt(_core.bytesToBigint64Str(this._bytes, i32(off), true, false));
  }

  readBigUInt64BE(offset?: number): bigint {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    return BigInt(_core.bytesToBigint64Str(this._bytes, i32(off), false, false));
  }

  writeBigInt64LE(value: bigint, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    const bs = _core.bigint64StrToBytes(value.toString(), true, true);
    for (let i: i32 = 0; i < 8; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 8;
  }

  writeBigInt64BE(value: bigint, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    const bs = _core.bigint64StrToBytes(value.toString(), false, true);
    for (let i: i32 = 0; i < 8; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 8;
  }

  writeBigUInt64LE(value: bigint, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    const bs = _core.bigint64StrToBytes(value.toString(), true, false);
    for (let i: i32 = 0; i < 8; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 8;
  }

  writeBigUInt64BE(value: bigint, offset?: number): number {
    const off = offset !== undefined ? Math.trunc(offset) : 0;
    checkRange(off, 8, f64(this._bytes.length));
    const bs = _core.bigint64StrToBytes(value.toString(), false, false);
    for (let i: i32 = 0; i < 8; i++) {
      this._bytes[i32(off) + i] = bs[i];
    }
    return off + 8;
  }

  readUIntLE(offset: number, byteLength: number): number {
    const off = Math.trunc(offset);
    const bl = Math.trunc(byteLength);
    if (bl < 1 || bl > 6) throw new RangeError("byteLength must be 1..6");
    checkRange(off, bl, f64(this._bytes.length));
    let val = 0;
    let mul = 1;
    for (let i = 0; i < bl; i++) {
      val += f64(this._bytes[i32(off + i)]) * mul;
      mul *= 256;
    }
    return val;
  }

  readUIntBE(offset: number, byteLength: number): number {
    const off = Math.trunc(offset);
    const bl = Math.trunc(byteLength);
    if (bl < 1 || bl > 6) throw new RangeError("byteLength must be 1..6");
    checkRange(off, bl, f64(this._bytes.length));
    let val = 0;
    for (let i = 0; i < bl; i++) {
      val = val * 256 + f64(this._bytes[i32(off + i)]);
    }
    return val;
  }

  readIntLE(offset: number, byteLength: number): number {
    const bl = Math.trunc(byteLength);
    let val = this.readUIntLE(offset, bl);
    const limit = Math.pow(2, bl * 8 - 1);
    if (val >= limit) val -= limit * 2;
    return val;
  }

  readIntBE(offset: number, byteLength: number): number {
    const bl = Math.trunc(byteLength);
    let val = this.readUIntBE(offset, bl);
    const limit = Math.pow(2, bl * 8 - 1);
    if (val >= limit) val -= limit * 2;
    return val;
  }

  writeUIntLE(value: number, offset: number, byteLength: number): number {
    const off = Math.trunc(offset);
    const bl = Math.trunc(byteLength);
    if (bl < 1 || bl > 6) throw new RangeError("byteLength must be 1..6");
    checkRange(off, bl, f64(this._bytes.length));
    let v = Math.trunc(value);
    for (let i = 0; i < bl; i++) {
      this._bytes[i32(off + i)] = u8(v & 0xff);
      v = Math.floor(v / 256);
    }
    return off + bl;
  }

  writeUIntBE(value: number, offset: number, byteLength: number): number {
    const off = Math.trunc(offset);
    const bl = Math.trunc(byteLength);
    if (bl < 1 || bl > 6) throw new RangeError("byteLength must be 1..6");
    checkRange(off, bl, f64(this._bytes.length));
    let v = Math.trunc(value);
    for (let i = bl - 1; i >= 0; i--) {
      this._bytes[i32(off + i)] = u8(v & 0xff);
      v = Math.floor(v / 256);
    }
    return off + bl;
  }

  writeIntLE(value: number, offset: number, byteLength: number): number {
    const bl = Math.trunc(byteLength);
    let v = Math.trunc(value);
    if (v < 0) v += Math.pow(2, bl * 8);
    return this.writeUIntLE(v, offset, bl);
  }

  writeIntBE(value: number, offset: number, byteLength: number): number {
    const bl = Math.trunc(byteLength);
    let v = Math.trunc(value);
    if (v < 0) v += Math.pow(2, bl * 8);
    return this.writeUIntBE(v, offset, bl);
  }

  swap16(): Buffer {
    const n = this._bytes.length;
    if (n % 2 !== 0) {
      throw new RangeError("Buffer size must be a multiple of 16-bits");
    }
    for (let i: i32 = 0; i < n; i += 2) {
      const tmp = this._bytes[i];
      this._bytes[i] = this._bytes[i + 1];
      this._bytes[i + 1] = tmp;
    }
    return this;
  }

  swap32(): Buffer {
    const n = this._bytes.length;
    if (n % 4 !== 0) {
      throw new RangeError("Buffer size must be a multiple of 32-bits");
    }
    for (let i: i32 = 0; i < n; i += 4) {
      const t0 = this._bytes[i];
      const t1 = this._bytes[i + 1];
      this._bytes[i] = this._bytes[i + 3];
      this._bytes[i + 1] = this._bytes[i + 2];
      this._bytes[i + 2] = t1;
      this._bytes[i + 3] = t0;
    }
    return this;
  }

  swap64(): Buffer {
    const n = this._bytes.length;
    if (n % 8 !== 0) {
      throw new RangeError("Buffer size must be a multiple of 64-bits");
    }
    for (let i: i32 = 0; i < n; i += 8) {
      for (let j: i32 = 0; j < 4; j++) {
        const tmp = this._bytes[i + j];
        this._bytes[i + j] = this._bytes[i + 7 - j];
        this._bytes[i + 7 - j] = tmp;
      }
    }
    return this;
  }

  values(): number[] {
    const out: number[] = [];
    for (let i: i32 = 0; i < this._bytes.length; i++) {
      out.push(f64(this._bytes[i]));
    }
    return out;
  }

  keys(): number[] {
    const out: number[] = [];
    for (let i: i32 = 0; i < this._bytes.length; i++) {
      out.push(f64(i));
    }
    return out;
  }

  entries(): [number, number][] {
    const out: [number, number][] = [];
    for (let i: i32 = 0; i < this._bytes.length; i++) {
      out.push([f64(i), f64(this._bytes[i])]);
    }
    return out;
  }

  toJSON(): { type: string; data: number[] } {
    return { type: "Buffer", data: this.values() };
  }
}

export interface BlobOptions {
  type?: string;
}

export class Blob {
  _bytes: u8[];
  size: number;
  type: string;

  constructor(sources?: (string | Buffer | Blob)[], options?: BlobOptions) {
    const parts: u8[] = [];
    if (sources !== undefined) {
      for (let i = 0; i < sources.length; i++) {
        const src = sources[i];
        let bs: u8[];
        if (src instanceof Buffer) {
          bs = src._bytes;
        } else if (src instanceof Blob) {
          bs = src._bytes;
        } else {
          bs = _core.strToBytes(src, "utf8");
        }
        for (let j: i32 = 0; j < bs.length; j++) {
          parts.push(bs[j]);
        }
      }
    }
    this._bytes = parts;
    this.size = f64(parts.length);
    this.type = options !== undefined && options.type !== undefined ? options.type.toLowerCase() : "";
  }

  async text(): Promise<string> {
    return _core.bytesToStr(this._bytes, "utf8");
  }

  async bytes(): Promise<u8[]> {
    const out: u8[] = [];
    for (let i: i32 = 0; i < this._bytes.length; i++) {
      out.push(this._bytes[i]);
    }
    return out;
  }

  slice(start?: number, end?: number, contentType?: string): Blob {
    const len = this.size;
    const s = clampIndex(start !== undefined ? start : 0, len);
    const e = clampIndex(end !== undefined ? end : len, len);
    const sub: u8[] = [];
    for (let i: i32 = i32(s); i < i32(e); i++) {
      sub.push(this._bytes[i]);
    }
    const b = new Blob([], { type: contentType !== undefined ? contentType : "" });
    b._bytes = sub;
    b.size = f64(sub.length);
    return b;
  }
}

export default {
  Buffer,
  Blob,
  kMaxLength,
  INSPECT_MAX_BYTES,
  atob,
  btoa,
};
