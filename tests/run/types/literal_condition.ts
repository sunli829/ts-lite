const HIDDEN: Record<string, true> = { a: true };
const terminal = Math.random() > 2;
const xs = [{ name: "a" }, { name: "b" }];
console.log(xs.filter((d) => (!terminal || !HIDDEN[d.name])).length);
const t: true = true;
if (t) console.log("t");
console.log(!HIDDEN["b"], !HIDDEN["a"]);
