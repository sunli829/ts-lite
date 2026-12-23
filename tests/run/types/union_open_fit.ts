type VS = { borderColor?: string; borderWidth?: number; opacity?: number };
type SP = VS | false | null | undefined | readonly SP[];
function render(s: SP): string { return s ? (Array.isArray(s) ? "arr" : `${(s as VS).borderColor}/${(s as VS).opacity}`) : "none"; }
let sel = true;
const st = sel && { borderColor: "red", borderWidth: 3 };
console.log(render(st));
sel = false;
console.log(render(sel && { borderColor: "red", borderWidth: 3 }));


function render2(s: SP): string { return s ? (Array.isArray(s) ? "arr" : `${(s as VS).borderColor}`) : "none"; }
const f = (style?: object) => render2(style);
console.log(f({ borderColor: "blue" }), f());
