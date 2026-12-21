// A variable of a union of literals keeps its type where none is expected,
// and a type argument inferred from object literals takes the named type
// the expected type gives (`Hop[]` for `Array.from(..., () => ({...}))`).
type Outcome = "nominal" | "hard" | "abort";
interface Hop { id: number; outcome: Outcome; note: string }
const failures: Record<number, [Outcome, string]> = { 3: ["abort", "x"] };
const notes = ["a", "b"];
const hs: Hop[] = Array.from({ length: 4 }, (_, i) => {
  const id = i + 1;
  const [outcome, note] = failures[id] ?? ["nominal", notes[i % 2]];
  return { id, outcome, note };
});
console.log(hs.map((h) => h.outcome + h.note).join(","));
