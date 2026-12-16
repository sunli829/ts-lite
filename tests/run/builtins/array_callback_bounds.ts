// Callback methods visit the elements present when they start; relative
// indices are truncated before counting from the end.
const a = [1, 2];
let calls = 0;
a.forEach((x) => {
  calls++;
  a.push(x);
});
console.log(calls, a.length);
const b = [1, 2, 3, 4];
console.log(b.map((x) => {
  if (x === 1) b.pop();
  return x * 10;
}));
console.log([1, 2, 3].slice(-1.5), [1, 2].at(-0.5), [1, 2].at(NaN), [1, 2, 3].indexOf(3, -1.5));
console.log([1, 2, 3, 4].fill(0, -2.5), [5, 6, 7].includes(5, -2.9));
console.log([3, 2, 1].findLast((x, i) => {
  return x > 1;
}));
