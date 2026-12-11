const re = /a/g;
console.log(re, [re], JSON.stringify({ re }), typeof re, re instanceof RegExp);
console.log(re.test("aa"), re.lastIndex, re.test("aa"), re.lastIndex, re.test("aa"), re.lastIndex);
const st = /foo/y;
st.lastIndex = 3;
console.log(st.test("barfoo"), st.lastIndex, st.test("barfoo"));
console.log("héllo wörld".match(/\p{L}+/gu), "😀x😀".split(/x/), "😀😀".replace(/(?:)/gu, "-"));
console.log("price: $30".replace(/\$(\d+)/, "$$$1.00"), "abc".replace(/b/, "[$`|$&|$']"));
console.log("2024-01-05".replace(/(?<y>\d+)-(?<m>\d+)-(?<d>\d+)/, "$<d>/$<m>/$<y>"));
console.log("a1b2c3".split(/\d/, 2), "a,b;c".split(/[,;]/), "abc".split(/(?:)/));
console.log(/(?<=\$)\d+/.exec("cost $42")?.[0], /\bfoo\b/i.test("a FOO b"));
const all = [..."x1y22".matchAll(/\d+/g)].map((m) => m[0]);
console.log(all, Array.from("ab".matchAll(/./g), (m) => m.index));
const m = "key=value".match(/(\w+)=(\w+)/);
if (m) {
  const [, k, v] = m;
  console.log(k, v, m.index, m.input);
}
console.log("Hello World".replace(/o/g, (match, offset) => `${match}@${offset}`));
console.log("a-b-c".replaceAll(/-/g, "+"), "aBc".replace(/b/i, (x) => x.toLowerCase()));
try { "a".replaceAll(/a/, "b"); } catch (e) { console.log((e as Error).name); }
try { "a".matchAll(/a/); } catch (e) { console.log((e as Error).name); }
const r3 = new RegExp(/x+/g);
const r4 = new RegExp(/x+/g, "i");
console.log(r3.flags, r4.flags, r3.source, new RegExp("").source, String(new RegExp("\n")));
console.log("line1\nline2".match(/^line\d$/gm), /a.c/s.test("a\nc"), /a.c/.test("a\nc"));
console.log("x".match(/(y)?x/), "abc".search("b"), "a.b".match("."), "aXbX".split("X"));
