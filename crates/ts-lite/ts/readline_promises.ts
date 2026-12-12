/**
 * Promise-based readline interface for `tsl:readline/promises`.
 *
 * Extends the event-driven {@link BaseInterface} from `tsl:readline` with an
 * async {@link Interface.question} method that writes a prompt and resolves
 * with the next received line.
 *
 * @example
 * ```ts
 * import { createInterface } from "tsl:readline/promises";
 * import { Readable } from "tsl:stream";
 *
 * const rl = createInterface({ input: Readable.from(["Alice\n"]) });
 * const name = await rl.question("Name? ");
 * rl.close();
 * ```
 *
 * @module
 */

import { Interface as BaseInterface, ReadlineOptions } from "tsl:readline";

export { ReadlineOptions };

/**
 * Promise-enabled readline interface extending `Interface` from `tsl:readline`.
 *
 * @example
 * ```ts
 * import { Interface } from "tsl:readline/promises";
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
   * @param options - Optional input and output streams for this interface.
   */
  constructor(options?: ReadlineOptions) {
    super(options);
  }

  /**
   * Writes `query` to the configured output stream (if any) and resolves with
   * the next line emitted by this interface.
   *
   * @param query - Prompt string written to `output` before waiting for input.
   * @returns A promise resolving to the user's input line without trailing line breaks.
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
