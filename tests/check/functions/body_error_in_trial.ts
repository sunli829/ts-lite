// A function whose return type is inferred, first needed inside a call
// being tried (a callback): the error in its body is reported.
function f(n: number) {
  const s: string = n;
  return s;
}
const b = [1].map((x) => f(x));
console.log(b);
