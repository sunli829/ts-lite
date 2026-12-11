// Symbols (M6.3, C7f). Compiled only into programs that mention `Symbol(`,
// `Symbol.for`, `Symbol.keyFor` or `symbol`; the checker maps the `symbol`
// type to this class. Each call of `Symbol()` creates a distinct value;
// equality is identity.

class __symbol {
  constructor(readonly description: string | undefined) {}
  toString(): string {
    return "Symbol(" + (this.description ?? "") + ")";
  }
}

function Symbol(description?: string): __symbol {
  return new __symbol(description);
}

const __symReg = new Map<string, __symbol>();
const __symRev = new Map<__symbol, string>();

function __symbolFor(key: string): __symbol {
  const existing = __symReg.get(key);
  if (existing !== undefined) {
    return existing;
  }
  const s = new __symbol(key);
  __symReg.set(key, s);
  __symRev.set(s, key);
  return s;
}

function __symbolKeyFor(sym: __symbol): string | undefined {
  return __symRev.get(sym);
}
