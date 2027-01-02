// nsh-core/nshs#43
interface Line {
  left?: string;
  right?: string;
}
const answer = JSON.parse('{"lines":[{"left":"Life"},[]]}') as { lines: Line[] };
console.log(answer.lines.map((l) => l.left ?? "-").join());

{
  interface L { left?: string; n?: number; sub?: { x?: number } }
  const ls = JSON.parse('[[],{"left":"q","n":2},[],{"sub":[]}]') as L[];
  console.log(ls.map((l) => `${l.left}/${l.n}/${l.sub?.x}`).join(" "), JSON.stringify(ls));
  const mixed = JSON.parse('[[],["x"],{"left":"q"}]') as (L | string[])[];
  console.log(mixed.map((m) => (Array.isArray(m) ? m.length : m.left)).join());
}

interface Hooks {
  done?: () => void;
  by?: { kind: "a" } | { kind: "b"; n: number };
}
const hooks = (JSON.parse('{"on":[]}') as { on: Hooks }).on;
console.log(hooks.done, hooks.by);
export {};
