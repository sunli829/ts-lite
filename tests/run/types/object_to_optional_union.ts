// An `object` used as a union with one object type of optional properties
// (a style prop): read by name as that object type.
type VS = { borderColor?: string; opacity?: number };
type SP = VS | false | null | undefined | readonly SP[];
function r1(s: VS | undefined): string {
  return s ? `${s.borderColor}` : "none";
}
function r2(s: VS | false | undefined): string {
  return s ? `${s.borderColor}/${s.opacity}` : "none";
}
function r3(s: SP): string {
  return s ? (Array.isArray(s) ? "arr" : `${(s as VS).borderColor}`) : "none";
}
const a = (style: object) => r1(style);
const b = (style: object) => r2(style);
const c = (style: object) => r3(style);
console.log(a({ borderColor: "x" }), b({ borderColor: "y", opacity: 1 }), c({ borderColor: "z" }));
