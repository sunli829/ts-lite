interface E { label: string; disabled: boolean }
const es: E[] | null = Math.random() > 2 ? null : [{ label: "A", disabled: false }];
const ls: { label: string }[] | null = es;
console.log(ls?.[0].label);
const one: E | null = { label: "B", disabled: true };
const o2: { label: string } | null = one;
console.log(o2?.label);
