/**
 * Built-in {@link RegExp} class for ECMAScript regular expression matching,
 * search, replacement, and splitting.
 *
 * Pattern compilation and execution are backed by the native regex engine;
 * this module maintains {@link RegExp.lastIndex}, flag accessors, capture
 * groups, and match index arrays.
 *
 * @remarks
 * Supported flags (canonically sorted in {@link RegExp.flags}):
 * - `d` ({@link RegExp.hasIndices}): attach `[start, end]` spans in `match.indices`.
 * - `g` ({@link RegExp.global}): match all occurrences and advance {@link RegExp.lastIndex}.
 * - `i` ({@link RegExp.ignoreCase}): case-insensitive matching.
 * - `m` ({@link RegExp.multiline}): `^` and `$` match start/end of each line.
 * - `s` ({@link RegExp.dotAll}): `.` matches line terminators (`\n`, `\r`, etc.).
 * - `u` ({@link RegExp.unicode}): full Unicode code-point semantics.
 * - `v` ({@link RegExp.unicodeSets}): extended Unicode set notation.
 * - `y` ({@link RegExp.sticky}): anchor match strictly at {@link RegExp.lastIndex}.
 *
 * @example
 * ```ts
 * const re = new RegExp("(\\w+)=(\\d+)", "g");
 * const match = re.exec("a=1 b=2");
 * console.log(match?.[1], match?.[2]); // "a" "1"
 * ```
 *
 * @module
 */

/** Match results: arrays with their details in the array's extra reference. */
declare module "native:regexp" {
  /** `parts` as an `exec` result with `info`'s `index`, `input`, ... */
  export function execArray(parts: (string | undefined)[], info: __MatchInfo): RegExpExecArray;
  /** `parts` as a `match` result with `info`'s details. */
  export function matchArray(parts: (string | undefined)[], info: __MatchInfo): RegExpMatchArray;
  /** `parts` as the `indices` of a match, with the groups' indices. */
  export function indicesArray(
    parts: ([number, number] | undefined)[],
    groups: Record<string, [number, number] | undefined> | undefined,
  ): RegExpIndicesArray;
}

import {
  execArray as __toExecArray,
  matchArray as __toMatchArray,
  indicesArray as __toIndicesArray,
  compile as __regexCompile,
  exec as __regexExec,
  execParts as __regexExecParts,
  names as __regexNames,
  replace as __regexReplace,
} from "native:regexp";

/** Reusable `[matchStart, matchEnd]` out-buffer for `__regexExecParts`. */
const __rxSpan: i32[] = [0, 0];

/** What a match array has besides its elements (`index < 0` means absent). */
class __MatchInfo {
  constructor(
    public index: number,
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
  if (
    !p.includes("/") &&
    !p.includes("\n") &&
    !p.includes("\r") &&
    !p.includes("\u2028") &&
    !p.includes("\u2029")
  ) {
    return p;
  }
  return __regexSourceEscape(p);
}

function __regexSourceEscape(p: string): string {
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
  if (f.length <= 1) {
    return f;
  }
  let out = "";
  if (f.includes("d")) out += "d";
  if (f.includes("g")) out += "g";
  if (f.includes("i")) out += "i";
  if (f.includes("m")) out += "m";
  if (f.includes("s")) out += "s";
  if (f.includes("u")) out += "u";
  if (f.includes("v")) out += "v";
  if (f.includes("y")) out += "y";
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

/**
 * Compiled ECMAScript regular expression supporting standard flags (`d`, `g`,
 * `i`, `m`, `s`, `u`, `v`, `y`), named capture groups, and match indices.
 *
 * @remarks
 * Regular expressions with the `g` (global) or `y` (sticky) flag are stateful:
 * each call to {@link exec} or {@link test} reads and updates
 * {@link lastIndex}. Reset `re.lastIndex = 0` when reusing a stateful regex on
 * a new input string.
 *
 * @example
 * Matching with named capture groups and indices:
 * ```ts
 * const dateRe = /(?<year>\d{4})-(?<month>\d{2})-(?<day>\d{2})/d;
 * const m = dateRe.exec("released 2026-12-10");
 * console.log(m?.groups?.year, m?.index); // "2026" 9
 * ```
 */
class RegExp {
  /** Escaped pattern source string (or `"(?:)"` for an empty pattern). */
  readonly source: string;
  /** Canonical alphabetically sorted string of enabled flag characters. */
  readonly flags: string;
  /** Zero-based index at which to start the next match when {@link global} or {@link sticky} is set. */
  lastIndex: number = 0;
  #re: number;
  #names: string[];
  #named: boolean;
  #global: boolean = false;
  #ignoreCase: boolean = false;
  #multiline: boolean = false;
  #sticky: boolean = false;
  #unicode: boolean = false;
  #unicodeSets: boolean = false;
  #dotAll: boolean = false;
  #hasIndices: boolean = false;
  #stateful: boolean;
  #slowExec: boolean;

  /**
   * Compiles a regular expression from a pattern string or clones an existing
   * `RegExp`.
   *
   * @remarks
   * - Passing an empty pattern `""` sets {@link source} to `"(?:)"` so
   *   {@link toString} produces valid literal notation `/(?:)/`.
   * - Forward slashes `/` and line terminators in string patterns are escaped
   *   in {@link source}.
   * - {@link flags} is always stored in canonical alphabetical order
   *   (`d`, `g`, `i`, `m`, `s`, `u`, `v`, `y`).
   * - When `pattern` is an existing `RegExp`, omitting `flags` preserves its
   *   flags; supplying `flags` (including `""`) replaces them. The new instance
   *   always starts with `lastIndex === 0`.
   *
   * @param pattern - Regular expression pattern text or an existing `RegExp` to copy.
   * @param flags - Optional flag characters (`d`, `g`, `i`, `m`, `s`, `u`, `v`, `y`). Overrides `pattern.flags` when cloning a `RegExp`.
   * @throws {SyntaxError} If the pattern or flags are invalid (e.g. duplicate or unknown flags, unbalanced parentheses).
   *
   * @example
   * Dynamic construction and cloning with modified flags:
   * ```ts
   * const word = new RegExp("\\bhello\\b", "i");
   * const globalWord = new RegExp(word, "gi");
   * console.log(globalWord.toString()); // "/\\bhello\\b/gi"
   * ```
   */
  constructor(pattern: string | RegExp, flags?: string) {
    const text = pattern instanceof RegExp ? pattern.#pattern() : pattern;
    const f = flags !== undefined ? flags : pattern instanceof RegExp ? pattern.flags : "";
    this.#re = __regexCompile(text, f);
    this.source = pattern instanceof RegExp ? pattern.source : __regexSource(text);
    const norm = __regexFlags(f);
    this.flags = norm;
    if (norm !== "") {
      this.#global = norm.includes("g");
      this.#ignoreCase = norm.includes("i");
      this.#multiline = norm.includes("m");
      this.#sticky = norm.includes("y");
      this.#unicode = norm.includes("u");
      this.#unicodeSets = norm.includes("v");
      this.#dotAll = norm.includes("s");
      this.#hasIndices = norm.includes("d");
    }
    this.#names = __regexNames(this.#re);
    this.#named = this.#names.length > 0;
    this.#stateful = this.#global || this.#sticky;
    this.#slowExec = this.#named || this.#hasIndices;
  }

  /** The pattern as compiled (`source` without the escaping of `/`). */
  #pattern(): string {
    return this.source === "(?:)" ? "" : this.source;
  }

  /**
   * Whether the global (`g`) flag is set.
   *
   * @returns `true` if matching finds all occurrences and advances {@link lastIndex}.
   */
  get global(): boolean {
    return this.#global;
  }
  /**
   * Whether the case-insensitive (`i`) flag is set.
   *
   * @returns `true` if matching ignores letter case.
   */
  get ignoreCase(): boolean {
    return this.#ignoreCase;
  }
  /**
   * Whether the multiline (`m`) flag is set.
   *
   * @returns `true` if `^` and `$` match line boundaries in addition to input boundaries.
   */
  get multiline(): boolean {
    return this.#multiline;
  }
  /**
   * Whether the sticky (`y`) flag is set.
   *
   * @returns `true` if matching is anchored strictly at {@link lastIndex}.
   */
  get sticky(): boolean {
    return this.#sticky;
  }
  /**
   * Whether the Unicode (`u`) flag is set.
   *
   * @returns `true` if Unicode code-point matching semantics are enabled.
   */
  get unicode(): boolean {
    return this.#unicode;
  }
  /**
   * Whether the Unicode sets (`v`) flag is set.
   *
   * @returns `true` if extended Unicode character class set operations are enabled.
   */
  get unicodeSets(): boolean {
    return this.#unicodeSets;
  }
  /**
   * Whether the dotAll (`s`) flag is set.
   *
   * @returns `true` if `.` matches line terminator characters.
   */
  get dotAll(): boolean {
    return this.#dotAll;
  }
  /**
   * Whether the match indices (`d`) flag is set.
   *
   * @returns `true` if {@link exec} populates start/end index spans on the result.
   */
  get hasIndices(): boolean {
    return this.#hasIndices;
  }

  /**
   * Tests whether this regular expression matches anywhere in `s`.
   *
   * @remarks
   * When {@link global} (`g`) or {@link sticky} (`y`) is set, matching starts
   * at {@link lastIndex}: a match advances `lastIndex` to the end of the match,
   * and a failed match resets `lastIndex` to `0`. Avoid reusing a `/g` regex
   * across repeated `test()` calls unless incremental scanning is intended.
   *
   * @param s - Input string to test.
   * @returns `true` if a match is found; otherwise `false`.
   *
   * @example
   * Testing a string with a non-global pattern vs. a sticky pattern:
   * ```ts
   * const emailLike = /^[^@\s]+@[^@\s]+\.[^@\s]+$/;
   * console.log(emailLike.test("ada@example.com")); // true
   *
   * const stickyDigits = /\d+/y;
   * stickyDigits.lastIndex = 5;
   * console.log(stickyDigits.test("code=1234")); // true
   * console.log(stickyDigits.lastIndex);         // 9
   * ```
   */
  test(s: string): boolean {
    return this.#find(s) !== null;
  }

  /**
   * Executes a search for a match in `s` and returns detailed match results.
   *
   * @remarks
   * - Element `0` of the returned array is the full matched substring; elements
   *   `1..n` correspond to parenthesized capturing groups, with unmatched
   *   optional groups represented as `undefined`.
   * - When {@link global} (`g`) or {@link sticky} (`y`) is enabled, searching
   *   starts at {@link lastIndex}. On a match, `lastIndex` is updated to the
   *   index immediately after the match; on failure (or if `lastIndex > s.length`),
   *   `lastIndex` is reset to `0` and `null` is returned.
   * - If the pattern contains named capture groups (`(?<name>...)`),
   *   `result.groups` maps each group name to its matched string or `undefined`.
   * - If {@link hasIndices} (`d`) is enabled, `result.indices` contains
   *   `[start, end]` pairs for the full match and each capture group.
   *
   * @param s - Input string to search.
   * @returns A `RegExpExecArray` containing the full match, capture groups, `index`, `input`, and optional `groups`/`indices`, or `null` if no match was found.
   *
   * @example
   * Iterating over all matches of a global regular expression:
   * ```ts
   * const pair = /(?<key>\w+)=(?<val>\d+)/g;
   * const input = "x=10 y=20";
   * let m: RegExpExecArray | null;
   * while ((m = pair.exec(input)) !== null) {
   *   console.log(m.groups?.key, "->", m.groups?.val, "at", m.index);
   * }
   * ```
   */
  exec(s: string): RegExpExecArray | null {
    if (this.#slowExec) {
      return this.#execSlow(s);
    }
    let start = 0;
    if (this.#stateful) {
      start = this.lastIndex;
      if (start > s.length) {
        this.lastIndex = 0;
        return null;
      }
    }
    const parts = __regexExecParts(this.#re, s, start, this.#sticky, __rxSpan);
    if (parts === null) {
      if (this.#stateful) {
        this.lastIndex = 0;
      }
      return null;
    }
    if (this.#stateful) {
      this.lastIndex = __rxSpan[1];
    }
    return __toExecArray(parts, new __MatchInfo(__rxSpan[0], s, undefined, undefined));
  }

  #execSlow(s: string): RegExpExecArray | null {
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
        const name = this.#names[i];
        if (name !== "") {
          const val = parts[i + 1];
          if (val !== undefined || g[name] === undefined) {
            g[name] = val;
          }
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
          const name = this.#names[i];
          if (name !== "") {
            const val = idxParts[i + 1];
            if (val !== undefined || ig[name] === undefined) {
              ig[name] = val;
            }
          }
        }
        idxGroups = ig;
      }
      indices = __toIndicesArray(idxParts, idxGroups);
    }
    return __toExecArray(parts, new __MatchInfo(r[0], s, groups, indices));
  }

  /**
   * Formats this regular expression in literal notation (`"/" + source + "/" + flags`).
   *
   * @returns String representation of the regular expression.
   *
   * @example
   * ```ts
   * console.log(new RegExp("a/b", "ig").toString()); // "/a\\/b/gi"
   * console.log(new RegExp("").toString());          // "/(?:)/"
   * ```
   */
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
    return __toMatchArray(parts, new __MatchInfo(-1, undefined, undefined, undefined));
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
  __replaceWith(s: string, f: (m: string, args: unknown[]) => string, all: boolean): string {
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
      const args: unknown[] = [];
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
          // A group that did not participate: `undefined` (as in
          // JavaScript, though typed `string`).
          let missing!: string;
          out.push(missing);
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
    return re.__replaceWith(s, (m: string, a: unknown[]): string => f(m), all);
  }
  static __strReplace2(
    s: string,
    re: RegExp,
    all: boolean,
    f: (m: string, p1: unknown) => string,
  ): string {
    return re.__replaceWith(s, (m: string, a: unknown[]): string => f(m, __regexArg(a, 0)), all);
  }
  static __strReplace3(
    s: string,
    re: RegExp,
    all: boolean,
    f: (m: string, p1: unknown, p2: unknown) => string,
  ): string {
    return re.__replaceWith(
      s,
      (m: string, a: unknown[]): string => f(m, __regexArg(a, 0), __regexArg(a, 1)),
      all,
    );
  }
  static __strReplace4(
    s: string,
    re: RegExp,
    all: boolean,
    f: (m: string, p1: unknown, p2: unknown, p3: unknown) => string,
  ): string {
    return re.__replaceWith(
      s,
      (m: string, a: unknown[]): string => f(m, __regexArg(a, 0), __regexArg(a, 1), __regexArg(a, 2)),
      all,
    );
  }
  static __strReplace5(
    s: string,
    re: RegExp,
    all: boolean,
    f: (m: string, p1: unknown, p2: unknown, p3: unknown, p4: unknown) => string,
  ): string {
    return re.__replaceWith(
      s,
      (m: string, a: unknown[]): string =>
        f(m, __regexArg(a, 0), __regexArg(a, 1), __regexArg(a, 2), __regexArg(a, 3)),
      all,
    );
  }
  static __strReplace6(
    s: string,
    re: RegExp,
    all: boolean,
    f: (m: string, p1: unknown, p2: unknown, p3: unknown, p4: unknown, p5: unknown) => string,
  ): string {
    return re.__replaceWith(
      s,
      (m: string, a: unknown[]): string =>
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

function __regexArg(a: unknown[], i: number): unknown {
  if (i < a.length) {
    return a[i];
  }
  return undefined;
}
