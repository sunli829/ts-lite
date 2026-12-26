// String and number methods (standard library S2).

const s = "  Hello, World  ";
const t = s.trim();
print(t + "|" + s.trimStart() + "|" + s.trimEnd() + "|");
print(t.toUpperCase() + " " + t.toLowerCase() + " " + t.length);
print("" + t.indexOf("o") + " " + t.indexOf("o", 5) + " " + t.lastIndexOf("o") + " " + t.indexOf("zz"));
print("" + t.includes("World") + " " + t.startsWith("Hell") + " " + t.endsWith("ld") + " " + t.startsWith("World", 7));
print(t.slice(7) + "|" + t.slice(-5) + "|" + t.slice(0, -7) + "|" + t.substring(5, 0) + "|" + t.slice(3, 1) + "|");
print(t.charAt(1) + " " + t.charCodeAt(0) + " " + t.charAt(99) + "|" + t.at(-1) + " " + (t.at(50) === undefined));
print("ab".repeat(3) + " " + "5".padStart(3, "0") + " " + "x".padEnd(4, "ab") + "|" + "7".padStart(3) + "|");
const parts = "a,b,,c".split(",");
print("" + parts.length + " " + parts[2].length + " " + parts[3] + " " + "abc".split("").length + " " + "a b c".split(" ", 2).length);
print("a-b-c".replace("-", "+") + " " + "a-b-c".replaceAll("-", "+") + " " + "abc".replaceAll("", "."));
print("" + "apple".localeCompare("banana") + " " + "b".localeCompare("a") + " " + "a".localeCompare("a"));
print("x".concat("y", "1", "true") + " " + String.fromCharCode(72, 105) + " " + String.fromCodePoint(0x1f600).length);
print("héllo wörld".toUpperCase() + " " + "héllo".slice(1, 3) + " " + "héllo".indexOf("l"));

// Numbers.
const n = 255;
print(n.toString() + " " + n.toString(16) + " " + n.toString(2) + " " + (0.5).toString(2) + " " + (-255).toString(36));
print((3.14159).toFixed(2) + " " + (2.5).toFixed(0) + " " + (1.005).toFixed(2) + " " + (-1.5).toFixed(0) + " " + (0.000001).toFixed(7) + " " + (1e21).toFixed(2));
print("" + parseInt("42px") + " " + parseInt("  -0x1F") + " " + parseInt("101", 2) + " " + parseInt("abc") + " " + parseInt("12.9"));
print("" + parseFloat("3.14abc") + " " + parseFloat("  -.5e2x") + " " + parseFloat("Infinity") + " " + parseFloat("e5") + " " + parseFloat("1e"));
print("" + Number.parseFloat("2.5") + " " + Number.parseInt("ff", 16) + " " + (true).toString());

// console.log goes to standard output.
console.log("console", 1, 2.5, true, null, [1, 2]);

try {
  print("x".repeat(-1));
} catch (e) {
  print(e.name + ": " + e.message);
}
try {
  print(n.toString(1));
} catch (e) {
  print(e.name + ": " + e.message);
}
