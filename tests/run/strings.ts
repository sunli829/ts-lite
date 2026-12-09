// Strings: UTF-8 byte semantics, indexing, building strings with garbage.
const ascii = "hello";
const utf8 = "héllo, 世界";
print(`${ascii.length} ${utf8.length}`);
print(`${ascii[0]} ${ascii[4]} ${utf8[1]} ${utf8[2]}`);

let i = 2;
print("index with number: " + ascii[i]);

// Count the bytes that start a UTF-8 code point.
function codePoints(s: string): i32 {
  let n: i32 = 0;
  for (let k: i32 = 0; k < s.length; k++) {
    const b = s[k];
    if ((b & 0xc0) != 0x80) {
      n++;
    }
  }
  return n;
}
print("code points: " + codePoints(utf8));

// Many temporary strings; only the last ones stay reachable.
let joined = "";
let last = "";
for (let k = 0; k < 2000; k++) {
  last = "item-" + k;
  if (k % 500 == 0) {
    joined += last + ";";
  }
}
print(joined + " last=" + last);
print(`comparison: ${"abc" == "ab" + "c"} ${"b" > "abc"}`);
print("out of range: " + ascii[5]);
