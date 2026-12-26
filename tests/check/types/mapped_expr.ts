// Errors in value-level mapped expressions.
const n = 5;
const a = { [P in keyof n]: 1 };
const arr = [1, 2];
const b = { [P in keyof arr as `k${P}`]: arr[P] };
function f(): number[] {
  return [1];
}
const c = { [P in keyof f()]: 1 };
