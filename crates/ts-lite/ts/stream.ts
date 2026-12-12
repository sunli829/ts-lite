import { EventEmitter } from "node:events";
import { Buffer } from "node:buffer";

export class Stream extends EventEmitter {}

export interface WritableOptions {
  highWaterMark?: number;
  write?: (chunk: any, encoding: string, cb: (err?: Error | null) => void) => void;
  final?: (cb: (err?: Error | null) => void) => void;
}

export class Writable extends Stream {
  writable: boolean = true;
  writableEnded: boolean = false;
  writableFinished: boolean = false;
  writableHighWaterMark: number = 16384;
  writableLength: number = 0;
  writableNeedDrain: boolean = false;
  destroyed: boolean = false;
  _writeFn: ((chunk: any, encoding: string, cb: (err?: Error | null) => void) => void) | null;
  _finalFn: ((cb: (err?: Error | null) => void) => void) | null;

  constructor(options?: WritableOptions) {
    super();
    if (options !== undefined && options.highWaterMark !== undefined) {
      this.writableHighWaterMark = options.highWaterMark;
    }
    this._writeFn =
      options !== undefined && options.write !== undefined ? options.write : null;
    this._finalFn =
      options !== undefined && options.final !== undefined ? options.final : null;
  }

  _write(chunk: any, encoding: string, callback: (err?: Error | null) => void): void {
    if (this._writeFn !== null) {
      this._writeFn(chunk, encoding, callback);
    } else {
      callback(null);
    }
  }

  _final(callback: (err?: Error | null) => void): void {
    if (this._finalFn !== null) {
      this._finalFn(callback);
    } else {
      callback(null);
    }
  }

  write(chunk: any, encodingOrCb?: any, maybeCb?: any): boolean {
    if (this.writableEnded || this.destroyed) {
      const err = new Error("write after end");
      this.emit("error", err);
      return false;
    }
    let encoding = "utf8";
    let cb: any = null;
    if (typeof encodingOrCb === "string") {
      encoding = encodingOrCb;
      if (typeof maybeCb === "function") cb = maybeCb;
    } else if (typeof encodingOrCb === "function") {
      cb = encodingOrCb;
    }
    const chunkLen =
      chunk instanceof Buffer
        ? chunk.length
        : typeof chunk === "string"
          ? chunk.length
          : 1;
    this.writableLength += chunkLen;
    const belowHwm = this.writableLength < this.writableHighWaterMark;
    if (!belowHwm) {
      this.writableNeedDrain = true;
    }
    this._write(chunk, encoding, (err?: Error | null) => {
      this.writableLength = Math.max(0, this.writableLength - chunkLen);
      if (err !== undefined && err !== null) {
        this.emit("error", err);
      } else if (this.writableNeedDrain && this.writableLength < this.writableHighWaterMark) {
        this.writableNeedDrain = false;
        Promise.resolve(undefined).then(() => {
          this.emit("drain");
        });
      }
      if (cb !== null) cb(err);
    });
    return belowHwm;
  }

  end(chunkOrCb?: any, encodingOrCb?: any, maybeCb?: any): Writable {
    let cb: any = null;
    if (typeof chunkOrCb === "function") {
      cb = chunkOrCb;
    } else if (chunkOrCb !== undefined) {
      this.write(chunkOrCb, typeof encodingOrCb === "string" ? encodingOrCb : "utf8");
      if (typeof encodingOrCb === "function") cb = encodingOrCb;
      else if (typeof maybeCb === "function") cb = maybeCb;
    }
    if (this.writableEnded) {
      if (cb !== null) cb();
      return this;
    }
    this.writableEnded = true;
    const finish = (err?: Error | null) => {
      if (err !== undefined && err !== null) {
        this.emit("error", err);
      }
      this.writableFinished = true;
      this.writable = false;
      this.emit("finish");
      if (cb !== null) cb();
    };
    this._final(finish);
    return this;
  }

  destroy(err?: Error): Writable {
    if (this.destroyed) return this;
    this.destroyed = true;
    this.writable = false;
    if (err !== undefined) {
      this.emit("error", err);
    }
    this.emit("close");
    return this;
  }
}

export class Readable extends Stream {
  readable: boolean = true;
  readableEnded: boolean = false;
  destroyed: boolean = false;
  _buffer: any[] = [];
  _eof: boolean = false;
  _flowing: boolean = false;
  _encoding: string | null = null;
  _readFn: ((size: number) => void) | null;

  constructor(options?: { read?: (size: number) => void }) {
    super();
    this._readFn =
      options !== undefined && options.read !== undefined ? options.read : null;
  }

  static from(iterable: any[]): Readable {
    const r = new Readable();
    for (let i = 0; i < iterable.length; i++) {
      r._buffer.push(iterable[i]);
    }
    r._eof = true;
    return r;
  }

  setEncoding(encoding: string): Readable {
    this._encoding = encoding;
    return this;
  }

  _read(size: number): void {
    if (this._readFn !== null) {
      this._readFn(size);
    }
  }

  push(chunk: any): boolean {
    if (chunk === null) {
      this._eof = true;
      if (this._flowing) {
        this._drain();
      }
      return false;
    }
    let val: any = chunk;
    if (this._encoding !== null && val instanceof Buffer) {
      val = val.toString(this._encoding);
    }
    this._buffer.push(val);
    if (this._flowing) {
      this._drain();
    }
    return true;
  }

  read(): any {
    if (this._buffer.length === 0 && !this._eof) {
      this._read(16384);
    }
    if (this._buffer.length > 0) {
      const item: any = this._buffer.shift();
      if (this._buffer.length === 0 && this._eof && !this.readableEnded) {
        this.readableEnded = true;
        this.readable = false;
        this.emit("end");
      }
      return item;
    }
    if (this._eof && !this.readableEnded) {
      this.readableEnded = true;
      this.readable = false;
      this.emit("end");
    }
    return null;
  }

  _drain(): void {
    if (!this._flowing || this.destroyed) return;
    if (this._buffer.length === 0 && !this._eof) {
      this._read(16384);
    }
    while (this._flowing && this._buffer.length > 0 && !this.destroyed) {
      const item: any = this._buffer.shift();
      this.emit("data", item);
    }
    if (this._flowing && this._buffer.length === 0 && this._eof && !this.readableEnded) {
      this.readableEnded = true;
      this.readable = false;
      this.emit("end");
    }
  }

  resume(): Readable {
    this._flowing = true;
    Promise.resolve(undefined).then(() => {
      this._drain();
    });
    return this;
  }

  pause(): Readable {
    this._flowing = false;
    return this;
  }

  isPaused(): boolean {
    return !this._flowing;
  }

  on(eventName: string, listener: any): Readable {
    super.on(eventName, listener);
    if (eventName === "data") {
      this.resume();
    }
    return this;
  }

  pipe(dest: any): any {
    this.on("data", (chunk: any) => {
      dest.write(chunk, undefined, undefined);
    });
    this.on("end", () => {
      dest.end(undefined, undefined, undefined);
    });
    this.on("error", (err: any) => {
      dest.emit("error", err);
    });
    return dest;
  }

  destroy(err?: Error): Readable {
    if (this.destroyed) return this;
    this.destroyed = true;
    this.readable = false;
    this._flowing = false;
    if (err !== undefined) {
      this.emit("error", err);
    }
    this.emit("close");
    return this;
  }
}

export class Transform extends Readable {
  writable: boolean = true;
  writableEnded: boolean = false;
  writableFinished: boolean = false;
  _transformFn: ((chunk: any, encoding: string, cb: (err?: Error | null, data?: any) => void) => void) | null;
  _flushFn: ((cb: (err?: Error | null, data?: any) => void) => void) | null;

  constructor(options?: {
    transform?: (chunk: any, encoding: string, cb: (err?: Error | null, data?: any) => void) => void;
    flush?: (cb: (err?: Error | null, data?: any) => void) => void;
  }) {
    super();
    this._transformFn =
      options !== undefined && options.transform !== undefined
        ? options.transform
        : null;
    this._flushFn =
      options !== undefined && options.flush !== undefined ? options.flush : null;
  }

  _transform(
    chunk: any,
    encoding: string,
    callback: (err?: Error | null, data?: any) => void
  ): void {
    if (this._transformFn !== null) {
      this._transformFn(chunk, encoding, callback);
    } else {
      callback(null, chunk);
    }
  }

  _flush(callback: (err?: Error | null, data?: any) => void): void {
    if (this._flushFn !== null) {
      this._flushFn(callback);
    } else {
      callback(null);
    }
  }

  write(chunk: any, encodingOrCb?: any, maybeCb?: any): boolean {
    if (this.writableEnded || this.destroyed) {
      this.emit("error", new Error("write after end"));
      return false;
    }
    let encoding = "utf8";
    let cb: any = null;
    if (typeof encodingOrCb === "string") {
      encoding = encodingOrCb;
      if (typeof maybeCb === "function") cb = maybeCb;
    } else if (typeof encodingOrCb === "function") {
      cb = encodingOrCb;
    }
    this._transform(chunk, encoding, (err?: Error | null, data?: any) => {
      if (err !== undefined && err !== null) {
        this.emit("error", err);
      } else if (data !== undefined) {
        this.push(data);
      }
      if (cb !== null) cb(err);
    });
    return true;
  }

  end(chunkOrCb?: any, encodingOrCb?: any, maybeCb?: any): Transform {
    let cb: any = null;
    if (typeof chunkOrCb === "function") {
      cb = chunkOrCb;
    } else if (chunkOrCb !== undefined) {
      this.write(chunkOrCb, typeof encodingOrCb === "string" ? encodingOrCb : "utf8");
      if (typeof encodingOrCb === "function") cb = encodingOrCb;
      else if (typeof maybeCb === "function") cb = maybeCb;
    }
    if (this.writableEnded) {
      if (cb !== null) cb();
      return this;
    }
    this.writableEnded = true;
    this._flush((err?: Error | null, data?: any) => {
      if (err !== undefined && err !== null) {
        this.emit("error", err);
      } else if (data !== undefined) {
        this.push(data);
      }
      this.push(null);
      this.writableFinished = true;
      this.writable = false;
      this.emit("finish");
      if (cb !== null) cb();
    });
    return this;
  }
}

export class PassThrough extends Transform {
  constructor() {
    super();
  }
}

export class Duplex extends Transform {}

export function finished(stream: any, callback: (err?: Error | null) => void): void {
  let done = false;
  const finish = (err?: Error | null) => {
    if (done) return;
    done = true;
    callback(err !== undefined ? err : null);
  };
  stream.once("finish", () => finish(null));
  stream.once("end", () => finish(null));
  stream.once("close", () => finish(null));
  stream.once("error", (err: any) =>
    finish(err instanceof Error ? err : new Error(String(err)))
  );
}

export function pipeline(...streamsAndCb: any[]): void {
  if (streamsAndCb.length < 2) {
    throw new TypeError("pipeline requires at least two streams");
  }
  const last = streamsAndCb[streamsAndCb.length - 1];
  const hasCb = typeof last === "function";
  const count = hasCb ? streamsAndCb.length - 1 : streamsAndCb.length;
  let cb: any = null;
  if (hasCb) cb = last;

  let cur: any = streamsAndCb[0];
  for (let i = 1; i < count; i++) {
    cur = cur.pipe(streamsAndCb[i]);
  }
  if (cb !== null) {
    finished(cur, (err?: Error | null) => cb(err));
  }
}

export default {
  Stream,
  Readable,
  Writable,
  Duplex,
  Transform,
  PassThrough,
  finished,
  pipeline,
};
