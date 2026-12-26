// Arrays: literals, indexing, push/pop, for...of, nested and reference
// elements, evaluation order.
const nums = [3, 1, 4, 1, 5, 9, 2, 6];
print(`length ${nums.length}, first ${nums[0]}, last ${nums[nums.length - 1]}`);

function sort(a: number[]): void {
  for (let i = 0; i < a.length; i++) {
    for (let j = 0; j + 1 < a.length - i; j++) {
      if (a[j] > a[j + 1]) {
        const t = a[j];
        a[j] = a[j + 1];
        a[j + 1] = t;
      }
    }
  }
}
sort(nums);
let line = "";
for (const n of nums) {
  line += n + " ";
}
print("sorted: " + line);

// Sieve of Eratosthenes with a number array.
function primes(limit: number): number[] {
  const composite: number[] = [];
  for (let i: number = 0; i <= limit; i++) {
    composite.push(0);
  }
  const out: number[] = [];
  for (let i: number = 2; i <= limit; i++) {
    if (composite[i] == 0) {
      out.push(i);
      for (let j = i * i; j <= limit; j += i) {
        composite[j] = 1;
      }
    }
  }
  return out;
}
const ps = primes(100);
print(`${ps.length} primes below 100, the last is ${ps[ps.length - 1]}`);

// Nested arrays.
const grid: number[][] = [];
for (let r = 0; r < 3; r++) {
  const row: number[] = [];
  for (let c = 0; c < 4; c++) {
    row.push(r * 10 + c);
  }
  grid.push(row);
}
grid[1][2] += 100;
print(`grid[1] = ${grid[1][0]},${grid[1][1]},${grid[1][2]},${grid[1][3]}`);

// Arrays of strings keep their elements alive across collections.
const words: string[] = [];
for (let i = 0; i < 300; i++) {
  words.push("w" + i);
}
let total = 0;
for (const w of words) {
  total += w.length;
}
print(`words: ${words.length}, total length ${total}, words[299] = ${words[299]}`);
print(`pop: ${words.pop()} ${words.pop()} -> ${words.length}`);

// Writing at index == length appends.
const grow: number[] = [];
grow[0] = 7;
grow[1] = 8;
print(`grow: ${grow.length} ${grow[0] + grow[1]}`);

// for...of with break/continue and labels; iteration over a string.
outer: for (const row of grid) {
  for (const v of row) {
    if (v == 1) {
      continue;
    }
    if (v > 20) {
      break outer;
    }
    if (v % 10 == 3) {
      continue outer;
    }
    print("v " + v);
  }
}
let chars = "";
for (const ch of "aé世!") {
  chars += "[" + ch + "]";
}
print(chars);

// The array and index of a compound assignment are evaluated once.
let calls = 0;
function at(i: number): number {
  calls++;
  return i;
}
const counts: number[] = [0, 0];
counts[at(1)] += 5;
counts[at(1)]++;
print(`counts ${counts[0]},${counts[1]} calls=${calls}`);

// Reference identity and booleans.
const same = grid[0] == grid[0];
const other = grid[0] == grid[1];
const flags = [true, false];
print(`identity ${same} ${other} flags ${flags[0]} ${flags[1]}`);

print("index " + nums[8]);
