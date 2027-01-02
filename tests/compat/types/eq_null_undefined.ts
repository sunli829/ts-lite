// nsh-core/nshs#44
const typed = (): number | null => 2;
const state = (): { level: number } | undefined => ({ level: 2 });
console.log(typed() === state()?.level);

const key = (): string | null => null;
const notice = (): { key: string } | undefined => undefined;
console.log(notice()?.key !== key());

{
  const u = (x: number | string | null, y: number | undefined) => x === y;
  console.log(u(1, 1), u("1", 1), u(null, undefined), u(2, 3));
  const o1 = { a: 1 };
  const e = (x: typeof o1 | null, y: typeof o1 | undefined) => [x === y, x !== y];
  console.log(e(o1, o1).join(), e(null, undefined).join(), e({ a: 1 }, o1).join());
}
export {};
