const s = "Hello, World";
console.log(s.charAt(1), s.charCodeAt(1), s.codePointAt(1), s.codePointAt(99), s.at(-1), s.at(99));
console.log(s.indexOf("o"), s.indexOf("o", 5), s.lastIndexOf("o"), s.lastIndexOf("o", 5), s.lastIndexOf("o", NaN));
console.log(s.includes("World"), s.startsWith("Hell"), s.endsWith("Hello", 5), s.endsWith("World"), s.endsWith("d", NaN));
console.log(s.slice(7), s.slice(-5, -1), s.slice(0, NaN), s.substring(7, 2), s.substring(3), s.substring(0, NaN));
console.log(s.toUpperCase(), s.toLowerCase(), " a ".trim() + "|", " a ".trimStart() + "|", " a ".trimEnd() + "|");
console.log("5".padStart(3, "0"), "5".padEnd(3), "ab".repeat(3), s.concat("!", "?"), "a".localeCompare("b"));
console.log(s.toString(), s.valueOf(), s.split(", "), s.replace("l", "L"), s.replaceAll("l", "L"));
const n = 255, i: number = 3.14159;
console.log(n.toString(), n.toString(16), i.toFixed(2), i.toFixed(), (1.5).valueOf(), true.toString(), false.valueOf());
try { n.toString(NaN); } catch (e) { console.log("RangeError ok"); }
