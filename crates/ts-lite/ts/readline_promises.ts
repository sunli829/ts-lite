/**
 * Promise-based readline interface for `readline/promises`.
 *
 * Extends the event-driven {@link BaseInterface} from `readline` with an
 * async {@link Interface.question} method that writes a prompt and resolves
 * with the next received line.
 *
 * @example
 * ```ts
 * import { createInterface } from "readline/promises";
 * import { Readable } from "stream";
 *
 * const rl = createInterface({ input: Readable.from(["Alice\n"]) });
 * const name = await rl.question("Name? ");
 * rl.close();
 * ```
 *
 * @module
 */

import { Interface as BaseInterface, ReadlineOptions } from "readline";

export { ReadlineOptions };

/**
 * Promise-enabled readline interface extending `Interface` from `readline`.
 *
 * @example
 * ```ts
 * import { Interface } from "readline/promises";
 *
 * const rl = new Interface();
 * const answerPromise = rl.question("Continue? ");
 * rl.write("yes\n");
 * const answer = await answerPromise; // "yes"
 * ```
 */
export class Interface extends BaseInterface {
  /**
   * Creates a new promise-based readline {@link Interface}.
   *
   * Automatically listens to `options.input`'s `"data"` and `"end"` events
   * when provided, and writes prompts passed to {@link Interface.question} to
   * `options.output` if configured.
   *
   * @param options - Optional input and output streams for this interface.
   */
  constructor(options?: ReadlineOptions) {
    super(options);
  }

  /**
   * Writes `query` to the configured `output` stream (if provided) and returns
   * a promise that resolves with the next `"line"` emitted by this interface.
   *
   * Attaches a one-shot listener (`this.once("line", ...)`) so each call
   * consumes a single line with its trailing `\n` or `\r\n` stripped. If no
   * `output` stream was configured, the prompt is skipped and the method
   * simply waits for the next line.
   *
   * @param query - Prompt string written to `output` before waiting for input.
   * @returns A promise resolving to the next received line without trailing line breaks.
   *
   * @example
   * ```ts
   * import { createInterface } from "readline/promises";
   * import { Writable } from "stream";
   *
   * const prompts: string[] = [];
   * const output = new Writable({
   *   write(chunk, _enc, cb) { prompts.push(String(chunk)); cb(); },
   * });
   * const rl = createInterface({ output });
   * const p = rl.question("Username: ");
   * rl.write("alice\n");
   * const username = await p; // "alice"
   * rl.close();
   * ```
   */
  question(query: string): Promise<string> {
    if (this._output !== undefined) {
      this._output.write(query);
    }
    return new Promise<string>((resolve) => {
      this.once("line", (line: string) => {
        resolve(line);
      });
    });
  }
}

/**
 * Creates and returns a new promise-based readline {@link Interface}.
 *
 * The returned interface inherits all event-driven capabilities from
 * `readline` (`"line"`, `"close"`, `write()`, `close()`) and adds the
 * promise-returning {@link Interface.question} method.
 *
 * @param options - Optional input and output streams for the interface.
 * @returns A newly constructed promise-based {@link Interface} instance.
 *
 * @example
 * ```ts
 * import { createInterface } from "readline/promises";
 * import { Readable } from "stream";
 *
 * const rl = createInterface({ input: Readable.from(["42\n"]) });
 * const answer = await rl.question("Answer? ");
 * console.log(answer); // "42"
 * rl.close();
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
