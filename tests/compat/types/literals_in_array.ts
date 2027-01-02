// nsh-core/nshs#61
type Step = { x: number } | { y: number } | { scale: number };
const steps = (n: number) => [{ x: n }, { y: n }, { scale: 2 }];
const sum = (list: Step[]): number => {
  let all = 0;
  for (const s of list) {
    if ("x" in s) all += s.x;
    else if ("y" in s) all += s.y * 10;
    else all += s.scale * 100;
  }
  return all;
};
const list: Step[] = steps(3);
console.log(sum(list), sum(steps(1)), list.length);
list.push({ x: 7 });
list[1] = { scale: 1 };
console.log(sum(list), JSON.stringify(list));
console.log(Object.keys(list[0]).join(), Object.keys(list[1]).join(), list.map((s) => Object.keys(s)[0]).join());
const own = steps(5);
const same: Step[] = own;
same.push({ y: 1 });
same[0] = { y: 8 };
console.log(own.length, own[0].x, own[0].y, own[3].y, own[3].scale, own[1].y);
own.push({ x: 1 });
console.log(same.length, sum(same));
const read: readonly Step[] = own;
console.log(read.length, read === own);
type Shape = { kind: "a"; size: number } | { kind: "b"; name: string };
const shapes = () => [{ kind: "a" as const, size: 2 }, { kind: "b" as const, name: "n" }];
const got: Shape[] = shapes();
for (const s of got) console.log(s.kind === "a" ? s.size + 1 : s.name.length);
const style = (on: boolean): { transform?: Step[] | string } => (on ? { transform: steps(1) } : { transform: "none" });
console.log(JSON.stringify(style(true)), JSON.stringify(style(false)));
const both = [...steps(1), ...list];
console.log(both.length, both.filter((s) => "x" in s).length);
