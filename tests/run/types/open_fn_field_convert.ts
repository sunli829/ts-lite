// Object types (an alias, a union with a function) read by name from an
// object whose function properties have another signature (fewer
// parameters, a wider result): adapted when read, as tsc allows.
type Props = { a?: (e: number, g: string) => boolean; b?: (e: number) => boolean | undefined; c?: string };
function take(p: (() => unknown) | Props): void {
  if (typeof p === "function") return;
  const ra = p.a ? p.a(1, "x") : "no a";
  const rb = p.b ? p.b(2) : "no b";
  console.log(String(ra), String(rb), String(p.c));
}
const exact = { a: (e: number, g: string) => g === "x", c: "exact" };
const fewer = { a: () => false, b: (e: number) => e > 1 };
const noArgs = { b: () => undefined };
take(exact);
take(fewer);
take(noArgs);
take(() => 1);
const all: Props[] = [exact, fewer, noArgs];
for (const p of all) take(p);
