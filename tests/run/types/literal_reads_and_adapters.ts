// Literal types read from declarations do not widen (only fresh literals
// do); `as const` objects with spreads keep their properties' types.
const frame = () => ({ r: 1, curve: "continuous", w: 1 }) as const;
const square = () => ({ ...frame(), width: 88 }) as const;
const a: "continuous" = frame().curve;
const b: "continuous" = square().curve;
const c: 88 = square().width;
type S = { curve?: "circular" | "continuous"; width?: number; r?: number };
const d: S = { ...square(), r: 2 };
const f = frame();
const o = { c: f.curve };
const z: "continuous" = o.c;
const arr = [f.curve];
const w: "continuous"[] = arr;
console.log(a, b, c, d.curve, z, w);
// (A variable narrowed to a literal by `===` widens, as in TypeScript.)
function k(s: string): string {
  if (s === "linux") {
    let t = s;
    t = "other";
    return t;
  }
  return s;
}
console.log(k("linux"), k("mac"));

// `keyof P & string`: the string keys of `P`.
interface Spec<P, E> {
  props: readonly (keyof P & string)[];
  events?: readonly (keyof E & string)[];
}
function nc<P extends object = {}, E extends object = {}>(name: string, spec: Spec<P, E>): string {
  return `${name}: ${spec.props.join(",")} / ${(spec.events ?? []).join(",")}`;
}
console.log(nc<{ label: string; checked: boolean }, { change: { checked: boolean } }>("host.switch", { props: ["label", "checked"], events: ["change"] }));

// `typeof f` of a function with a rest parameter keeps it.
function j(...ps: string[]): string {
  return ps.join("/");
}
const kj: typeof j = j;
const mj: typeof j = (...xs: string[]) => xs.join("-");
console.log(kj("a", "b"), mj("c", "d"));

// A function taking `any` rest arguments given one with fewer parameters.
function later(handler: (...args: any[]) => void, ...args: any[]): void {
  handler(...args);
}
const fa = (v: undefined) => console.log("a", v);
const fb = (v: number | undefined) => console.log("b", v);
later(fa);
later(fb, 5);

// Methods where an object type of function properties is expected.
class Box {
  v = false;
  set(x: boolean): void {
    this.v = x;
  }
}
interface HasSet {
  set(x: boolean): void;
}
const change = (value: { set: (v: boolean) => void }, to: boolean) => value.set(to);
const bx = new Box();
change(bx, true);
console.log(bx.v);
const hs: HasSet = bx;
change(hs, false);
console.log(bx.v);
change({ set: (x: boolean) => console.log("o", x) }, true);

// A callback whose parameter takes the expected one and whose result
// converts to the expected one.
interface TouchPoint {
  identifier: number;
  locationX: number;
  locationY: number;
}
interface Ev extends TouchPoint {
  touches: TouchPoint[];
  stop(): void;
}
type Props = { onGrant?: (e: Ev) => boolean | undefined; onMove?: (e: Ev) => void };
function use(p: Props) {
  const e: Ev = { identifier: 1, locationX: 3, locationY: 4, touches: [], stop() {} };
  console.log(p.onGrant?.(e));
  p.onMove?.(e);
}
const at = (e: { locationX: number; locationY: number }) => console.log(e.locationX + e.locationY);
const parts = {
  onGrant: (e: { locationX: number; locationY: number }) => {
    at(e);
    return true;
  },
  onMove: at,
};
use({ ...parts });
const g: ((e: Ev) => boolean | undefined) | undefined = (e: { locationX: number }) => e.locationX > 0;
console.log(g?.({ identifier: 2, locationX: -1, locationY: 0, touches: [], stop() {} }));
