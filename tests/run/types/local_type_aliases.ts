// Type aliases declared inside functions (generators and async ones too).
function phases(): string {
  type Phase = "idle" | "sent" | "done";
  let p: Phase = "idle";
  const next = (q: Phase): Phase => (q === "idle" ? "sent" : "done");
  p = next(p);
  return p;
}
function rows(): number {
  type Row = { header: string } | { name: string; n: number };
  const rs: Row[] = [{ header: "h" }, { name: "a", n: 2 }];
  let total = 0;
  for (const r of rs) if ("n" in r) total += r.n;
  return total;
}
async function later(): Promise<string> {
  type Phase = { label: string };
  const p: Phase = { label: "async" };
  await Promise.resolve(0);
  return p.label;
}
function* gen(): Generator<number> {
  type Pair = [number, number];
  const pair: Pair = [1, 2];
  yield pair[0] + pair[1];
}
console.log(phases(), rows(), [...gen()].join(","));
later().then((s) => console.log(s));
