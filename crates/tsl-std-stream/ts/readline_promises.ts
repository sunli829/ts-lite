import { Interface as BaseInterface, ReadlineOptions } from "node:readline";

export { ReadlineOptions };

export class Interface extends BaseInterface {
  constructor(options?: ReadlineOptions) {
    super(options);
  }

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

export function createInterface(options?: ReadlineOptions): Interface {
  return new Interface(options);
}

export default {
  Interface,
  createInterface,
};
