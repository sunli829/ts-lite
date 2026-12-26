type K = "a" | "b" | "c";
type S = "x" | "y";
const voices: Partial<Record<K, S>> = { a: "x", b: "y" };
function play(s: S): string { return s; }
function f(kind: K | undefined, other: K | undefined): string {
  const v = kind && voices[kind];
  let r = "";
  if (v) r += play(v);
  const w = kind && kind !== other && voices[kind];
  if (w) r += play(w);
  return r;
}
type Tone = "up" | "down";
function color(t: Tone): string { return t; }
const ST: { value: string; tone: Tone | "faint" }[] = [{ value: "a", tone: "up" }];
function g(value: string): string {
  const tone = ST.find((s) => s.value === value)?.tone ?? "faint";
  return tone === "faint" ? "F" : color(tone);
}
console.log(f("a", "b"), f("c", undefined), g("a"), g("z"));
