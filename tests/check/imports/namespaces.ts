namespace N {
  export function f(): number {
    return 1;
  }
  export namespace Inner {
    export const k = 2;
  }
}
const a = N;
const b = N.g();
const c: string = N.Inner.k;
const d: N.Missing = 1;
N.Inner.k = 3;
