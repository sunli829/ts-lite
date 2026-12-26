// A dictionary (`{ position: "absolute", ...style }` with a `Record` style)
// for an object type of optional properties: its entries read by name.
type VS = { position?: "absolute" | "relative"; top?: number; left?: number };
type SP = VS | false | null | undefined | readonly SP[];
function show(s: SP) {
  console.log(JSON.stringify(s));
}
function show3(s: VS) {
  console.log(s.top, s.position, s.left);
}
const at = (style: Record<string, number>) => ({ position: "absolute" as const, ...style });
show(at({ top: 0, left: 5 }));
show3(at({ top: 3 }));
