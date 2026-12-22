// Byte array writes and reads.
function sieve(n: number): number {
  const flags: number[] = [];
  for (let i: number = 0; i <= n; i++) {
    flags.push(1);
  }
  let count: number = 0;
  for (let i: number = 2; i <= n; i++) {
    if (flags[i] == 1) {
      count++;
      for (let j: number = i * 2; j <= n; j += i) {
        flags[j] = 0;
      }
    }
  }
  return count;
}

print("" + sieve(20000000));
