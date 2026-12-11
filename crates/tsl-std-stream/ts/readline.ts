import { EventEmitter } from "node:events";
import { Buffer } from "node:buffer";

export class Interface extends EventEmitter {
  _buf: string = "";
  _closed: boolean = false;
  _input: any;

  constructor(options?: { input?: any; output?: any }) {
    super();
    this._input = undefined;
    if (options !== undefined) {
      this._input = options.input;
    }
    if (this._input !== undefined && this._input !== null) {
      this._input.on("data", (chunk: any) => {
        const text = chunk instanceof Buffer ? chunk.toString("utf8") : String(chunk);
        this.write(text);
      });
      this._input.on("end", () => {
        this.close();
      });
    }
  }

  write(data: string): void {
    if (this._closed) return;
    this._buf += data;
    let start = 0;
    for (let i = 0; i < this._buf.length; i++) {
      const ch = this._buf[i];
      if (ch === "\n") {
        let end = i;
        if (end > start && this._buf[end - 1] === "\r") {
          end--;
        }
        const line = this._buf.slice(start, end);
        start = i + 1;
        this.emit("line", line);
      }
    }
    this._buf = this._buf.slice(start);
  }

  close(): void {
    if (this._closed) return;
    if (this._buf.length > 0) {
      let line = this._buf;
      if (line.endsWith("\r")) {
        line = line.slice(0, line.length - 1);
      }
      this._buf = "";
      this.emit("line", line);
    }
    this._closed = true;
    this.emit("close");
  }
}

export function createInterface(options?: { input?: any; output?: any }): Interface {
  return new Interface(options);
}

export default {
  Interface,
  createInterface,
};
