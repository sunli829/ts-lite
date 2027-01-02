// nsh-core/nshs#64: literal types where a tuple with a rest is expected.
const sum = ([label, ...values]: readonly [string, ...number[]]): string =>
  label.toUpperCase() + values.reduce((a, b) => a + b, 0);
const fixed = ["a", 1] as const;
const longer = ["b", 1, 2, 3] as const;
console.log(sum(fixed), sum(longer), sum(["c"]));
const keys = { all: ["todos"] as const, one: (id: number) => ["todos", id] as const };
const head = (key: readonly [string, ...unknown[]]): string => key[0].slice(0, 4);
console.log(head(keys.all), head(keys.one(7)), keys.one(7)[1]);
const list: (readonly [string, ...number[]])[] = [fixed, longer];
console.log(list.map(sum).join(), list[1].length);
export {};
