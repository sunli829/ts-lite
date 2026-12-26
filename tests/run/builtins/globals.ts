// Module-level variables shared with functions; exports.
let counter = 0;
const step: number = 3;

function bump(): number {
  counter = counter + 1;
  return step * 2;
}

export function total(times: number): number {
  let t: number = 0;
  for (let k: number = 0; k < times; k++) {
    t += bump();
  }
  return t;
}

print("total(4) = " + total(4) + ", counter = " + counter);
