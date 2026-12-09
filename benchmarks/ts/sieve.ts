// Byte array writes and reads.
function sieve(n: i32): i32 {
  const flags: u8[] = [];
  for (let i: i32 = 0; i <= n; i++) {
    flags.push(u8(1));
  }
  let count: i32 = 0;
  for (let i: i32 = 2; i <= n; i++) {
    if (flags[i] == u8(1)) {
      count++;
      for (let j: i32 = i * 2; j <= n; j += i) {
        flags[j] = u8(0);
      }
    }
  }
  return count;
}

print("" + sieve(20000000));
