import { Buffer } from "node:buffer";

function utf8ExpectedLen(firstByte: number): number {
  if ((firstByte & 0x80) === 0) return 1;
  if ((firstByte & 0xe0) === 0xc0) return 2;
  if ((firstByte & 0xf0) === 0xe0) return 3;
  if ((firstByte & 0xf8) === 0xf0) return 4;
  return 1;
}

export class StringDecoder {
  encoding: string = "utf8";
  _pending: u8[] = [];

  constructor(encoding?: string) {
    const enc = encoding !== undefined ? encoding.toLowerCase() : "utf8";
    if (enc === "utf-8" || enc === "utf8") {
      this.encoding = "utf8";
    } else if (enc === "utf-16le" || enc === "utf16le" || enc === "ucs2" || enc === "ucs-2") {
      this.encoding = "utf16le";
    } else if (enc === "base64") {
      this.encoding = "base64";
    } else if (enc === "latin1" || enc === "binary") {
      this.encoding = "latin1";
    } else if (enc === "ascii") {
      this.encoding = "ascii";
    } else if (enc === "hex") {
      this.encoding = "hex";
    } else {
      throw new TypeError(`Unknown encoding: ${encoding}`);
    }
    this._pending = [];
  }

  write(buffer: Buffer | string): string {
    const input = typeof buffer === "string" ? Buffer.from(buffer, "utf8") : buffer;
    if (input.length === 0) return "";
    const combined: u8[] = [];
    for (let i: i32 = 0; i < this._pending.length; i++) {
      combined.push(this._pending[i]);
    }
    for (let i: i32 = 0; i < input._bytes.length; i++) {
      combined.push(input._bytes[i]);
    }
    this._pending = [];

    if (this.encoding === "utf8") {
      // Find trailing incomplete UTF-8 sequence (at most 3 bytes).
      const len = f64(combined.length);
      let cut = len;
      let back = 1;
      while (back <= 3 && len - back >= 0) {
        const b = f64(combined[i32(len - back)]);
        if ((b & 0xc0) !== 0x80) {
          const need = utf8ExpectedLen(b);
          if (need > back) {
            cut = len - back;
          }
          break;
        }
        back++;
      }
      for (let i = i32(cut); i < combined.length; i++) {
        this._pending.push(combined[i]);
      }
      if (cut === 0) return "";
      const emit: u8[] = [];
      for (let i: i32 = 0; i < i32(cut); i++) {
        emit.push(combined[i]);
      }
      return new Buffer(emit).toString("utf8");
    }

    if (this.encoding === "utf16le") {
      const len = combined.length;
      if (len % 2 !== 0) {
        this._pending.push(combined[len - 1]);
        const emit: u8[] = [];
        for (let i: i32 = 0; i < len - 1; i++) emit.push(combined[i]);
        return new Buffer(emit).toString("utf16le");
      }
      return new Buffer(combined).toString("utf16le");
    }

    if (this.encoding === "base64") {
      const rem = combined.length % 3;
      const cut = combined.length - rem;
      for (let i: i32 = cut; i < combined.length; i++) {
        this._pending.push(combined[i]);
      }
      if (cut === 0) return "";
      const emit: u8[] = [];
      for (let i: i32 = 0; i < cut; i++) emit.push(combined[i]);
      return new Buffer(emit).toString("base64");
    }

    return new Buffer(combined).toString(this.encoding);
  }

  end(buffer?: Buffer | string): string {
    let out = "";
    if (buffer !== undefined) {
      out += this.write(buffer);
    }
    if (this._pending.length > 0) {
      const rest = new Buffer(this._pending);
      this._pending = [];
      out += rest.toString(this.encoding);
    }
    return out;
  }
}

export default {
  StringDecoder,
};
