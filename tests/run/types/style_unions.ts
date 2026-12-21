// Style-like unions: interface subtypes in unions, recursive array types,
// spreads with a union expected type.
interface ViewStyle { flexDirection?: "row" | "column"; height?: number; width?: number }
interface InputStyle extends ViewStyle { color?: string }
type RecursiveArray<T> = readonly (T | RecursiveArray<T>)[];
type StyleProp = ViewStyle | false | null | undefined | RecursiveArray<ViewStyle | false | null | undefined>;

function describe(s: StyleProp): string {
  if (!s) return `${s}`;
  if (Array.isArray(s)) return `array of ${s.length}`;
  const v = s as ViewStyle;
  return `${v.flexDirection} ${v.height} ${v.width}`;
}

// A union with a subtype of one of the target's members.
function pick(input: boolean): InputStyle | StyleProp {
  return input ? { color: "red", height: 1 } : [{ width: 2 }, false];
}
const a: StyleProp = pick(true);
const b: StyleProp = pick(false);
console.log(describe(a), describe(b));

// A narrowed variable of a wider union, as another union.
const wide: InputStyle | StyleProp = Math.random() < 2 ? { height: 3 } : undefined;
const narrow: StyleProp = wide;
console.log(describe(narrow));

// A spread of a literal or a call, with the context of the literal.
function look() {
  return {
    get style(): InputStyle {
      return { flexDirection: "row", height: 4 };
    },
  };
}
function view(p: { style?: StyleProp }) {
  return describe(p.style);
}
for (const t of [true, false]) {
  console.log(view({ ...(t ? { style: { flexDirection: "column", height: 2 } } : look()) }));
}

// A spread where the expected type is a union with one object type: the
// properties it lacks are not copied.
function text(): InputStyle {
  return { color: "blue", height: 5, width: 6 };
}
const style: StyleProp = { ...text(), width: 7 };
console.log(describe(style));

// Truthiness removes always-falsy literal members.
function flag(v: false | 0 | "" | { n: number } | null): number {
  if (v) return v.n;
  return -1;
}
console.log(flag({ n: 8 }), flag(false), flag(0), flag(""), flag(null));
export {};
