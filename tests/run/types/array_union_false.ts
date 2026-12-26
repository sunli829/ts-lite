type O = { label: string };
const a: O[] = [{ label: "x" }];
const b: readonly (O | false | null)[] = a;
const c: O | false | null = a[0];
console.log(b.length, c);
