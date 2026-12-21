// Tuples spread into an array literal where a tuple is expected.
type Bezier = [number, number, number, number];
const easings: { name: string; bezier: Bezier }[] = [{ name: "a", bezier: [0, 0, 1, 1] }];
const preset = (name: string): Bezier => [...(easings.find((e) => e.name === name) ?? easings[0]).bezier];
const p: [number, string, number] = [1, ...(["x", 2] as [string, number])];
console.log(preset("a").join(","), p.join(","));
