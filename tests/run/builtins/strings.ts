// Strings: UTF-16 code units (as in JavaScript), indexing, concatenation
// (cons strings), substrings (sliced strings) and strings with garbage.
const ascii = "hello";
const text = "héllo, 世界 😀";
print(`${ascii.length} ${text.length}`);
print(`${ascii[0]} ${ascii[4]} ${text[1]} ${text[7]}`);
print(`${text.charCodeAt(1)} ${text.charCodeAt(11)} ${text.charCodeAt(12)}`);
print(`${text.codePointAt(11)} ${text.codePointAt(12)}`);

let i = 2;
print("index with number: " + ascii[i]);

// Code points by for...of; units by index.
let points = 0;
for (const c of text) {
  points++;
}
print(`code points: ${points}, units: ${text.length}`);
let units = "";
for (let k = 0; k < text.length; k++) {
  units += text.charCodeAt(k).toString(16) + " ";
}
print(units);

// Unpaired surrogates survive slicing and concatenation.
const half = text.slice(0, 12);
print(`${half.length} ${half.charCodeAt(11)} ${(half + text.slice(12)) === text}`);
print(`${String.fromCharCode(0xd83d, 0xde00) === "😀"}`);
print(`${String.fromCodePoint(0x1f600) === "😀"}`);

// Long concatenations and substrings of them.
let rope = "";
for (let k = 0; k < 100; k++) {
  rope += "part" + k + ",";
}
print(`${rope.length} ${rope.slice(0, 20)} ${rope.substring(rope.length - 12)}`);
print(`${rope.indexOf("part50,")} ${rope[100]} ${rope.split(",").length}`);
const middle = rope.slice(30, 70);
print(`${middle} ${middle.slice(5, 25)} ${middle.slice(5, 25).length}`);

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
print(`comparison: ${"abc" == "ab" + "c"} ${"b" > "abc"} ${"\u{ffff}" < "😀"}`);
print("out of range: " + ascii[5]);
