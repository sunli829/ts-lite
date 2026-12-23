// A function-typed property of each member of a union of objects, called.
const tabs = [
  { value: "A", label: "A", body: () => "a" },
  { value: "B", label: "B", body: () => "b" },
] as const;
const pick = (v: string) => tabs.find((t) => t.value === v) ?? tabs[0];
console.log(pick("B").body(), pick("Z").body());
