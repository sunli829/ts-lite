const re = /(\d+)-(\d+)/;
console.log(re.test("a 12-34 b"), re.source, re.flags, re.global, String(re));
const m = re.exec("a 12-34 b");
if (m) {
  console.log(m[0], m[1], m[2], m.index, m.input, m.length, m.groups);
}
const g = /a(b)?/g;
let x: RegExpExecArray | null;
while ((x = g.exec("ab a ab")) !== null) {
  console.log(x[0], x[1], x.index, g.lastIndex);
}
const gm = "2024-01-05".match(/(?<y>\d{4})-(?<m>\d\d)/);
console.log(gm?.groups?.y, gm?.groups?.m, gm?.groups?.z);
console.log("a1b22c333".match(/\d+/g), "abc".match(/x/g));
console.log("x".search(/x/), "abc".search(/z/));
console.log("a-b_c".replace(/[-_]/g, " "), "John Smith".replace(/(\w+)\s(\w+)/, "$2, $1"));
console.log("aaa".replace(/a/g, (m) => m.toUpperCase()), "3 4".replace(/(\d)/g, (_, d) => String(Number(d) * 2)));
console.log("a, b,c".split(/\s*,\s*/), "abc".split(/(b)/), "".split(/,/));
for (const mm of "k1=v1;k2=v2".matchAll(/(\w+)=(\w+)/g)) console.log(mm[1], mm[2], mm.index);
const r2 = new RegExp("a/b", "gi");
console.log(r2.source, r2.flags, r2.ignoreCase, r2.toString());
const words: string[] = "one two".match(/\w+/g) ?? [];
console.log(words.length);
console.log("x.y".replace(".", (m) => "[" + m + "]"), "a.b.c".replaceAll(".", "-"));
try { new RegExp("("); } catch (e) { console.log(e instanceof SyntaxError); }
