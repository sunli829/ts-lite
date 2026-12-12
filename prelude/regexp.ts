// Regular expressions (C6b), compiled only into programs that use them.
// Matching is done by the runtime (`tsl_runtime::regex`, the `regress`
// engine); this file keeps `lastIndex` and builds the results.
//
// A match result is a real array of `string | undefined` (groups that did
// not participate are `undefined`), typed `RegExpExecArray` /
// `RegExpMatchArray`; its `index`, `input` and `groups` are a
// `__MatchInfo` kept in the array's extra reference.

/** What a match array has besides its elements. */
class __MatchInfo {
  constructor(
    public index: number | undefined,
    public input: string | undefined,
    public groups: Record<string, string | undefined> | undefined,
    public indices: RegExpIndicesArray | undefined,
  ) {}
}

/** `source` as JavaScript shows it: `/` and line terminators escaped. */
function __regexSource(p: string): string {
  if (p === "") {
    return "(?:)";
  }
  let out = "";
  let inClass = false;
  for (let i = 0; i < p.length; i++) {
    const c = p[i];
    if (c === "\\" && i + 1 < p.length) {
      out += c + p[i + 1];
      i++;
    } else if (c === "/" && !inClass) {
      out += "\\/";
    } else if (c === "\n") {
      out += "\\n";
    } else if (c === "\r") {
      out += "\\r";
    } else if (c === "\u2028") {
      out += "\\u2028";
    } else if (c === "\u2029") {
      out += "\\u2029";
    } else {
      if (c === "[") {
        inClass = true;
      } else if (c === "]") {
        inClass = false;
      }
      out += c;
    }
  }
  return out;
}

/** The flags in the order of `RegExp.prototype.flags`. */
function __regexFlags(f: string): string {
  let out = "";
  const order = "dgimsuvy";
  for (let i = 0; i < order.length; i++) {
    if (f.includes(order[i])) {
      out += order[i];
    }
  }
  return out;
}

/** The position after `i` (a code point further with `unicode`). */
function __regexAdvance(s: string, i: number, unicode: boolean): number {
  if (unicode && i + 1 < s.length) {
    const c = s.charCodeAt(i);
    const d = s.charCodeAt(i + 1);
    if (c >= 0xd800 && c < 0xdc00 && d >= 0xdc00 && d < 0xe000) {
      return i + 2;
    }
  }
  return i + 1;
}

class RegExp {
  readonly source: string;
  readonly flags: string;
  lastIndex: number = 0;
  #re: number;
  #names: string[];
  #named: boolean;

  constructor(pattern: string | RegExp, flags?: string) {
    const text = pattern instanceof RegExp ? pattern.#pattern() : pattern;
    const f = flags !== undefined ? flags : pattern instanceof RegExp ? pattern.flags : "";
    this.#re = __regexCompile(text, f);
    this.source = pattern instanceof RegExp ? pattern.source : __regexSource(text);
    this.flags = __regexFlags(f);
    this.#names = __regexNames(this.#re);
    this.#named = this.#names.some((n) => n !== "");
  }

  /** The pattern as compiled (`source` without the escaping of `/`). */
  #pattern(): string {
    return this.source === "(?:)" ? "" : this.source;
  }

  get global(): boolean {
    return this.flags.includes("g");
  }
  get ignoreCase(): boolean {
    return this.flags.includes("i");
  }
  get multiline(): boolean {
    return this.flags.includes("m");
  }
  get sticky(): boolean {
    return this.flags.includes("y");
  }
  get unicode(): boolean {
    return this.flags.includes("u");
  }
  get unicodeSets(): boolean {
    return this.flags.includes("v");
  }
  get dotAll(): boolean {
    return this.flags.includes("s");
  }
  get hasIndices(): boolean {
    return this.flags.includes("d");
  }

  test(s: string): boolean {
    return this.#find(s) !== null;
  }

  exec(s: string): RegExpExecArray | null {
    const r = this.#find(s);
    if (r === null) {
      return null;
    }
    const parts: (string | undefined)[] = [];
    for (let i = 0; i < r.length; i += 2) {
      parts.push(r[i] < 0 ? undefined : s.substring(r[i], r[i + 1]));
    }
    let groups: Record<string, string | undefined> | undefined = undefined;
    if (this.#named) {
      const g: Record<string, string | undefined> = {};
      for (let i = 0; i < this.#names.length; i++) {
        if (this.#names[i] !== "") {
          g[this.#names[i]] = parts[i + 1];
        }
      }
      groups = g;
    }
    let indices: RegExpIndicesArray | undefined = undefined;
    if (this.hasIndices) {
      const idxParts: ([number, number] | undefined)[] = [];
      for (let i = 0; i < r.length; i += 2) {
        if (r[i] < 0) {
          idxParts.push(undefined);
        } else {
          const span: [number, number] = [r[i], r[i + 1]];
          idxParts.push(span);
        }
      }
      let idxGroups: Record<string, [number, number] | undefined> | undefined = undefined;
      if (this.#named) {
        const ig: Record<string, [number, number] | undefined> = {};
        for (let i = 0; i < this.#names.length; i++) {
          if (this.#names[i] !== "") {
            ig[this.#names[i]] = idxParts[i + 1];
          }
        }
        idxGroups = ig;
      }
      indices = __toIndicesArray(idxParts, idxGroups);
    }
    return __toExecArray(parts, new __MatchInfo(r[0], s, groups, indices));
  }

  toString(): string {
    return "/" + this.source + "/" + this.flags;
  }

  /** The next match as start / end pairs, updating `lastIndex`. */
  #find(s: string): number[] | null {
    const g = this.global || this.sticky;
    const start = g ? this.lastIndex : 0;
    if (start > s.length) {
      this.lastIndex = 0;
      return null;
    }
    const r = __regexExec(this.#re, s, start);
    if (r.length === 0 || (this.sticky && r[0] !== start)) {
      if (g) {
        this.lastIndex = 0;
      }
      return null;
    }
    if (g) {
      this.lastIndex = r[1];
    }
    return r;
  }

  /** `s.match(this)`. */
  __match(s: string): RegExpMatchArray | null {
    if (!this.global) {
      return this.exec(s);
    }
    const all = this.__matchGlobal(s);
    if (all === null) {
      return null;
    }
    const parts: (string | undefined)[] = [];
    for (const x of all) {
      parts.push(x);
    }
    return __toMatchArray(parts, new __MatchInfo(undefined, undefined, undefined, undefined));
  }

  /** `s.match(this)` for a regular expression known to have the `g` flag: the matched strings. */
  __matchGlobal(s: string): string[] | null {
    this.lastIndex = 0;
    const all: string[] = [];
    while (true) {
      const r = this.#find(s);
      if (r === null) {
        break;
      }
      all.push(s.substring(r[0], r[1]));
      if (r[0] === r[1]) {
        this.lastIndex = __regexAdvance(s, this.lastIndex, this.unicode || this.unicodeSets);
      }
    }
    return all.length === 0 ? null : all;
  }

  /** `s.matchAll(this)`. */
  __matchAll(s: string): Generator<RegExpExecArray> {
    if (!this.global) {
      throw new TypeError("String.prototype.matchAll called with a non-global RegExp argument");
    }
    const copy = new RegExp(this);
    copy.lastIndex = this.lastIndex;
    return __regexMatches(copy, s);
  }

  /** `s.search(this)`. */
  __search(s: string): number {
    const r = __regexExec(this.#re, s, 0);
    if (r.length === 0 || (this.sticky && r[0] !== 0)) {
      return -1;
    }
    return r[0];
  }

  /** `s.replace(this, text)` / `s.replaceAll(this, text)`. */
  __replace(s: string, text: string, all: boolean): string {
    if (all && !this.global) {
      throw new TypeError("replaceAll must be called with a global RegExp");
    }
    if (this.sticky) {
      if (this.global) {
        this.lastIndex = 0;
        return __regexReplace(this.#re, s, text, -1);
      }
      const start = this.lastIndex;
      const r = this.#find(s);
      if (r === null) {
        return s;
      }
      return __regexReplace(this.#re, s, text, start + 2);
    }
    if (this.global) {
      this.lastIndex = 0;
    }
    return __regexReplace(this.#re, s, text, this.global ? 1 : 0);
  }

  /** `s.replace(this, f)` / `s.replaceAll(this, f)`: `f` gets the match and the other arguments in an array. */
  __replaceWith(s: string, f: (m: string, args: any[]) => string, all: boolean): string {
    if (all && !this.global) {
      throw new TypeError("replaceAll must be called with a global RegExp");
    }
    if (this.global) {
      this.lastIndex = 0;
    }
    let out = "";
    let last = 0;
    while (true) {
      const m = this.exec(s);
      if (m === null) {
        break;
      }
      const whole = m[0]!;
      const at = m.index;
      const args: any[] = [];
      for (let i = 1; i < m.length; i++) {
        args.push(m[i]);
      }
      args.push(at);
      args.push(s);
      if (m.groups !== undefined) {
        args.push(m.groups);
      }
      out += s.substring(last, at) + f(whole, args);
      last = at + whole.length;
      if (!this.global) {
        break;
      }
      if (whole === "") {
        this.lastIndex = __regexAdvance(s, this.lastIndex, this.unicode || this.unicodeSets);
      }
    }
    return out + s.substring(last);
  }

  /** `s.split(this, limit)`. */
  __split(s: string, limit?: number): string[] {
    const max = limit === undefined ? 4294967295 : limit >>> 0;
    const out: string[] = [];
    if (max === 0) {
      return out;
    }
    if (s === "") {
      const r = __regexExec(this.#re, s, 0);
      if (r.length === 0) {
        out.push(s);
      }
      return out;
    }
    let p = 0;
    let q = 0;
    while (q < s.length) {
      const r = __regexExec(this.#re, s, q);
      if (r.length === 0 || r[0] >= s.length) {
        break;
      }
      const e = r[1];
      if (e === p || (r[0] === r[1] && r[0] === p)) {
        q = __regexAdvance(s, r[0], this.unicode || this.unicodeSets);
        continue;
      }
      out.push(s.substring(p, r[0]));
      if (out.length === max) {
        return out;
      }
      for (let i = 2; i < r.length; i += 2) {
        if (r[i] < 0) {
          // A group that did not participate: `undefined` in JavaScript.
          out.push("");
        } else {
          out.push(s.substring(r[i], r[i + 1]));
        }
        if (out.length === max) {
          return out;
        }
      }
      p = e;
      q = e === r[0] ? __regexAdvance(s, e, this.unicode || this.unicodeSets) : e;
    }
    out.push(s.substring(p));
    return out;
  }

  /** Escapes the special characters of `s` for a pattern. */
  static __escape(s: string): string {
    let out = "";
    for (let i = 0; i < s.length; i++) {
      const c = s[i];
      if ("\\^$.*+?()[]{}|/".includes(c)) {
        out += "\\";
      }
      out += c;
    }
    return out;
  }

  // `s.replace(re, f)` with a callback of 1 to 6 parameters (the checker
  // picks the one for the callback): the match, then the other arguments
  // (groups, the position, the text, the named groups) as `any`.

  static __strReplace1(s: string, re: RegExp, all: boolean, f: (m: string) => string): string {
    return re.__replaceWith(s, (m: string, a: any[]): string => f(m), all);
  }
  static __strReplace2(
    s: string,
    re: RegExp,
    all: boolean,
    f: (m: string, p1: any) => string,
  ): string {
    return re.__replaceWith(s, (m: string, a: any[]): string => f(m, __regexArg(a, 0)), all);
  }
  static __strReplace3(
    s: string,
    re: RegExp,
    all: boolean,
    f: (m: string, p1: any, p2: any) => string,
  ): string {
    return re.__replaceWith(
      s,
      (m: string, a: any[]): string => f(m, __regexArg(a, 0), __regexArg(a, 1)),
      all,
    );
  }
  static __strReplace4(
    s: string,
    re: RegExp,
    all: boolean,
    f: (m: string, p1: any, p2: any, p3: any) => string,
  ): string {
    return re.__replaceWith(
      s,
      (m: string, a: any[]): string => f(m, __regexArg(a, 0), __regexArg(a, 1), __regexArg(a, 2)),
      all,
    );
  }
  static __strReplace5(
    s: string,
    re: RegExp,
    all: boolean,
    f: (m: string, p1: any, p2: any, p3: any, p4: any) => string,
  ): string {
    return re.__replaceWith(
      s,
      (m: string, a: any[]): string =>
        f(m, __regexArg(a, 0), __regexArg(a, 1), __regexArg(a, 2), __regexArg(a, 3)),
      all,
    );
  }
  static __strReplace6(
    s: string,
    re: RegExp,
    all: boolean,
    f: (m: string, p1: any, p2: any, p3: any, p4: any, p5: any) => string,
  ): string {
    return re.__replaceWith(
      s,
      (m: string, a: any[]): string =>
        f(
          m,
          __regexArg(a, 0),
          __regexArg(a, 1),
          __regexArg(a, 2),
          __regexArg(a, 3),
          __regexArg(a, 4),
        ),
      all,
    );
  }
}

function* __regexMatches(re: RegExp, s: string): Generator<RegExpExecArray> {
  // (Variables live across `yield` are not narrowed: `next` is checked
  // without them.)
  for (let m = re.exec(s); m !== null; m = re.exec(s)) {
    const found: RegExpExecArray = m!;
    if (found[0] === "") {
      re.lastIndex = __regexAdvance(s, re.lastIndex, re.unicode || re.unicodeSets);
    }
    yield found;
  }
}

function __regexArg(a: any[], i: number): any {
  if (i < a.length) {
    return a[i];
  }
  return undefined;
}
