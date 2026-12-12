import {
  shout,
  brighten,
  asyncShout,
  asyncFail,
  vmArgs,
  bumpCounter,
} from "native:example";

export class Greeter {
  private prefix: string;

  constructor(prefix: string) {
    this.prefix = prefix;
  }

  greet(name: string): string {
    return this.prefix + ": " + shout(name);
  }

  async greetAsync(name: string, delayMs: i32): Promise<string> {
    const out = await asyncShout(name, delayMs);
    return this.prefix + ": " + out;
  }
}

export function brightenCopy(pixels: u8[], by: i32): u8[] {
  const out: u8[] = [];
  for (let i = 0; i < pixels.length; i++) {
    out.push(pixels[i]);
  }
  brighten(out, by);
  return out;
}

export { asyncFail, vmArgs, bumpCounter };
