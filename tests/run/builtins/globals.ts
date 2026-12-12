// Module-level variables shared with functions; exports.
let counter = 0;
const step: i32 = 3;

function bump(): i32 {
  counter = counter + 1;
  return step * 2;
}

export function total(times: i32): i32 {
  let t: i32 = 0;
  for (let k: i32 = 0; k < times; k++) {
    t += bump();
  }
  return t;
}

print("total(4) = " + total(4) + ", counter = " + counter);
