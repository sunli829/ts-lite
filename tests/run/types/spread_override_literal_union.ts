// A spread's optional property of a union with a literal member (`false`)
// over an earlier value: the union kept, `false` not widened to `boolean`.
type S = { color?: string };
type SP = S | false | null | undefined | readonly SP[];
interface P { style?: SP; n?: number }
function g(p: P): string {
  return JSON.stringify(p.style);
}
function f(input: P) {
  return g({ style: {}, ...input });
}
function h(p: P) {
  const x: SP = p.style !== undefined ? p.style : {};
  return JSON.stringify(x);
}
console.log(f({ style: false }), f({}), f({ style: { color: "r" } }));
console.log(h({ style: false }), h({}));
