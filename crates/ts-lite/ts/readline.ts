/**
 * Line-by-line stream reader interface for `tsl:readline`.
 *
 * Splits incoming text or {@link Buffer} chunks on `\n` and `\r\n` boundaries
 * and emits `"line"` events for each completed line, followed by `"close"`
 * when finished.
 *
 * @example
 * ```ts
 * import { createInterface } from "tsl:readline";
 * import { Readable } from "tsl:stream";
 *
 * const rl = createInterface({ input: Readable.from(["first\nsecond\n"]) });
 * rl.on("line", (line: string) => console.log(line));
 * ```
 *
 * @module
 */

import { EventEmitter } from "tsl:events";
import { Buffer } from "tsl:buffer";
import { Writable } from "tsl:stream";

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
 * import { Interface } from "tsl:readline";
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
   * its `"data"` and `"end"` events.
   *
   * @param options - Optional input and output streams for this interface.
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
      inp.on("data", (chunk: any) => {
        const text = chunk instanceof Buffer ? chunk.toString("utf8") : String(chunk);
        this.write(text);
      });
      inp.on("end", () => {
        this.close();
      });
    }
  }

  /**
   * Feeds text into the line buffer and emits a `"line"` event for each
   * complete line terminated by `\n` or `\r\n`.
   *
   * Ignored once the interface has been closed via {@link Interface.close}.
   *
   * @param data - Text chunk to append to the internal line buffer.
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
   * Closes the interface, flushing any remaining buffered text as a final
   * `"line"` event before emitting `"close"`.
   *
   * Subsequent calls after the interface is already closed are no-ops.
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
 * @param options - Optional input and output streams for the interface.
 * @returns A newly constructed {@link Interface} instance.
 */
export function createInterface(options?: ReadlineOptions): Interface {
  return new Interface(options);
}

/** Default export bundling {@link Interface} and {@link createInterface}. */
export default {
  Interface,
  createInterface,
};
