/**
 * Line-by-line stream reader interface for `readline`.
 *
 * Splits incoming text or {@link Buffer} chunks on `\n` and `\r\n` boundaries
 * and emits `"line"` events for each completed line, followed by `"close"`
 * when finished.
 *
 * @example
 * ```ts
 * import { createInterface } from "readline";
 * import { Readable } from "stream";
 *
 * const rl = createInterface({ input: Readable.from(["first\nsecond\n"]) });
 * rl.on("line", (line: string) => console.log(line));
 * ```
 *
 * @module
 */

import { EventEmitter } from "events";
import { Buffer } from "buffer";
import { Writable } from "stream";

/**
 * Configuration options passed to {@link createInterface} and
 * {@link Interface}.
 */
export interface ReadlineOptions {
  /** Readable event source emitting `"data"` and `"end"` events to read lines from. */
  input?: EventEmitter;
  /** Optional writable destination stream for prompts or echoed output. */
  output?: Writable;
}

/**
 * Event-driven line reader that buffers incoming data and emits a `"line"`
 * event for every `\n`- or `\r\n`-delimited line and a `"close"` event when
 * closed.
 *
 * @example
 * ```ts
 * import { Interface } from "readline";
 *
 * const rl = new Interface();
 * rl.on("line", (line: string) => console.log("got:", line));
 * rl.write("hello\r\nworld");
 * rl.close();
 * ```
 */
export class Interface extends EventEmitter {
  _buf: string = "";
  _closed: boolean = false;
  _input: EventEmitter | undefined;
  _output: Writable | undefined;

  /**
   * Creates a new readline {@link Interface}.
   *
   * When `options.input` is provided, listeners are automatically attached to
   * its `"data"` event (decoding {@link Buffer} chunks as UTF-8 and coercing
   * other chunks via `String(...)` before passing them to {@link Interface.write})
   * and its `"end"` event (calling {@link Interface.close}). When `options` or
   * `options.input` is omitted, feed text manually via {@link Interface.write}
   * and {@link Interface.close}.
   *
   * @param options - Optional input and output streams for this interface.
   *
   * @example
   * ```ts
   * import { Interface } from "readline";
   * import { Readable } from "stream";
   *
   * const rl = new Interface({ input: Readable.from(["line 1\n", "line 2\n"]) });
   * rl.on("line", (line: string) => console.log(line));
   * rl.on("close", () => console.log("done"));
   * ```
   */
  constructor(options?: ReadlineOptions) {
    super();
    this._input = undefined;
    this._output = undefined;
    if (options !== undefined) {
      this._input = options.input;
      this._output = options.output;
    }
    const inp = this._input;
    if (inp !== undefined) {
      inp.on("data", (chunk: unknown) => {
        const text = chunk instanceof Buffer ? chunk.toString("utf8") : String(chunk);
        this.write(text);
      });
      inp.on("end", () => {
        this.close();
      });
    }
  }

  /**
   * Feeds text into the internal line buffer and synchronously emits a `"line"`
   * event for every complete line terminated by `\n` or `\r\n` (with the line
   * terminator stripped).
   *
   * Any trailing text without a newline remains buffered until a subsequent
   * `write()` completes the line or {@link Interface.close} flushes it. Calls
   * made after the interface has been closed are silently ignored.
   *
   * @param data - Text chunk to append to the internal line buffer.
   *
   * @example
   * ```ts
   * import { createInterface } from "readline";
   *
   * const lines: string[] = [];
   * const rl = createInterface();
   * rl.on("line", (line: string) => lines.push(line));
   * rl.write("hel");
   * rl.write("lo\r\nwor");
   * rl.write("ld\n");
   * // lines === ["hello", "world"]
   * ```
   */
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

  /**
   * Closes the interface, flushing any remaining unterminated text in the
   * buffer (stripping a single trailing `\r` if present) as a final `"line"`
   * event before emitting `"close"`.
   *
   * Once closed, further calls to {@link Interface.write} and `close()` are
   * no-ops.
   *
   * @example
   * ```ts
   * import { createInterface } from "readline";
   *
   * const lines: string[] = [];
   * const rl = createInterface();
   * rl.on("line", (line: string) => lines.push(line));
   * rl.on("close", () => console.log("total lines:", lines.length));
   * rl.write("final line without newline");
   * rl.close(); // emits "line" with "final line without newline", then "close"
   * ```
   */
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

/**
 * Creates and returns a new readline {@link Interface}.
 *
 * If `options.input` is supplied, incoming `"data"` chunks are automatically
 * split into `"line"` events and `"end"` closes the interface. Omit `input`
 * to push chunks manually with {@link Interface.write}.
 *
 * @param options - Optional input and output streams for the interface.
 * @returns A newly constructed {@link Interface} instance.
 *
 * @example
 * ```ts
 * import { createInterface } from "readline";
 * import { Readable } from "stream";
 *
 * const rl = createInterface({ input: Readable.from(["alpha\nbeta\ngamma"]) });
 * const collected: string[] = [];
 * rl.on("line", (line: string) => collected.push(line));
 * rl.on("close", () => {
 *   // collected === ["alpha", "beta", "gamma"]
 * });
 * ```
 */
export function createInterface(options?: ReadlineOptions): Interface {
  return new Interface(options);
}

/** Default export bundling {@link Interface} and {@link createInterface}. */
export default {
  Interface,
  createInterface,
};
