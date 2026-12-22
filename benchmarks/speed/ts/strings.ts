// Number formatting, concatenation and string comparison.
function build(n: number): number {
  let total: number = 0;
  for (let i: number = 0; i < n; i++) {
    const s = "item-" + i + "-" + i * 7;
    total += s.length;
  }
  return total;
}

function compare(n: number): number {
  const words: string[] = [];
  for (let i: number = 0; i < 1000; i++) {
    words.push("w" + ((i * 7919) % 1000));
  }
  let less: number = 0;
  for (let k: number = 0; k < n; k++) {
    for (let i: number = 1; i < 1000; i++) {
      if (words[i - 1] < words[i]) {
        less++;
      }
    }
  }
  return less;
}

print("" + build(1000000));
print("" + compare(2000));
