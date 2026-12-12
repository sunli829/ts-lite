// Symbols (M6.3, C7f). Compiled only into programs that mention `Symbol(`,
// `Symbol.for`, `Symbol.keyFor` or `symbol`; the checker maps the `symbol`
// type to this class. Each call of `Symbol()` creates a distinct value;
// equality is identity.

const __symReg = new Map<string, __symbol>();
const __symRev = new Map<__symbol, string>();

class __symbol {
  static readonly iterator: __symbol = new __symbol("Symbol.iterator");
  static readonly asyncIterator: __symbol = new __symbol("Symbol.asyncIterator");
  static readonly dispose: __symbol = new __symbol("Symbol.dispose");
  static readonly asyncDispose: __symbol = new __symbol("Symbol.asyncDispose");
  static readonly toStringTag: __symbol = new __symbol("Symbol.toStringTag");
  constructor(readonly description: string | undefined) {}
  toString(): string {
    return "Symbol(" + (this.description ?? "") + ")";
  }
  static for(key: string): __symbol {
    const existing = __symReg.get(key);
    if (existing !== undefined) {
      return existing;
    }
    const s = new __symbol(key);
    __symReg.set(key, s);
    __symRev.set(s, key);
    return s;
  }
  static keyFor(sym: __symbol): string | undefined {
    return __symRev.get(sym);
  }
}

interface Disposable {
  [Symbol.dispose](): void;
}

interface AsyncDisposable {
  [Symbol.asyncDispose](): Promise<void>;
}

function Symbol(description?: string): __symbol {
  return new __symbol(description);
}
