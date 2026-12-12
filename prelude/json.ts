// `JSON`: `parse<T>` parses straight into `T` (inferred from the expected
// type when not written; `any` without one, as in TypeScript).

class JSON {
  static parse<T = any>(text: string): T {
    return __jsonParse<T>(text);
  }
  // Generic so that an object literal argument keeps its own type.
  static stringify<T>(value: T, replacer?: null, space?: number | string): string {
    return __jsonStringify(value, space);
  }
}
