// Symbols (M6.3). Compiled only into programs that mention `Symbol(` or
// `symbol`; the checker maps the `symbol` type to this class. Each call of
// `Symbol()` creates a distinct value; equality is identity.

class __symbol {
  constructor(readonly description: string | null) {}
  toString(): string {
    return "Symbol(" + (this.description ?? "") + ")";
  }
}

function Symbol(description?: string): __symbol {
  return new __symbol(description ?? null);
}
