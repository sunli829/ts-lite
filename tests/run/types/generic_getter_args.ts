// Type parameters inferred from object literals with getters, also once
// a property name is read through getters elsewhere; arrays of objects
// lacking optional properties used as arrays of the object type.
function pick<T extends string>(p: {
  options: readonly { value: T; label: string; count?: number }[];
  value: T;
  onChange: (v: T) => void;
}): string {
  p.onChange(p.value);
  return p.options.map((o) => `${o.label}=${o.value}:${o.count}`).join(",");
}
const nums = [1, 2];
console.log(
  pick({
    get options() {
      return nums.map((n) => ({ value: String(n), label: "n" + n }));
    },
    get value() {
      return String(nums[0]);
    },
    onChange: (v) => console.log("changed", v.length),
  }),
);
const RANGES = [
  { value: "10", label: "ten" },
  { value: "20", label: "twenty" },
] as const;
let cur: (typeof RANGES)[number]["value"] = "20";
console.log(pick({ options: RANGES, value: cur, onChange: (next) => (cur = next) }), cur);
