// Object helpers (S5, C7f): dictionary values/entries/assign and overloaded
// `Object.fromEntries`.

class __Object {
  static values<T>(d: Record<string, T>): T[] {
    const out: T[] = [];
    for (const k in d) {
      out.push(d[k]!);
    }
    return out;
  }

  static entries<T>(d: Record<string, T>): [string, T][] {
    const out: [string, T][] = [];
    for (const k in d) {
      const e: [string, T] = [k, d[k]!];
      out.push(e);
    }
    return out;
  }

  static fromEntries<V>(entries: [string, V][]): Record<string, V>;
  static fromEntries<V>(entries: Map<string, V>): Record<string, V>;
  static fromEntries<V>(entries: [string, V][] | Map<string, V>): Record<string, V> {
    const out: Record<string, V> = {};
    if (Array.isArray(entries)) {
      for (const e of entries) {
        out[e[0]] = e[1];
      }
    } else {
      for (const e of entries) {
        out[e[0]] = e[1];
      }
    }
    return out;
  }

  /** `Object.assign` from an `any` value or a dictionary: copies at run time. */
  static assign(target: any, src: any): void {
    for (const k of Object.keys(src)) {
      target[k] = src[k];
    }
  }

  static assignDict<T>(target: Record<string, T>, src: Record<string, T>): void {
    for (const k in src) {
      target[k] = src[k]!;
    }
  }

  static assignToDict<T>(target: Record<string, T>, src: any): void {
    for (const k of Object.keys(src)) {
      target[k] = src[k] as T;
    }
  }

  static assignFromDict<T>(target: any, src: Record<string, T>): void {
    for (const k in src) {
      target[k] = src[k]!;
    }
  }
}
