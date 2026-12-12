// Number formatting, concatenation and string comparison.
function build(n: i32): i32 {
  let total: i32 = 0;
  for (let i: i32 = 0; i < n; i++) {
    const s = "item-" + i + "-" + i * 7;
    total += s.length;
  }
  return total;
}

function compare(n: i32): i32 {
  const words: string[] = [];
  for (let i: i32 = 0; i < 1000; i++) {
    words.push("w" + ((i * 7919) % 1000));
  }
  let less: i32 = 0;
  for (let k: i32 = 0; k < n; k++) {
    for (let i: i32 = 1; i < 1000; i++) {
      if (words[i - 1] < words[i]) {
        less++;
      }
    }
  }
  return less;
}

print("" + build(1000000));
print("" + compare(2000));
