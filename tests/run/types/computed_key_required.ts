type P = { x: string; y: string; z: string };
let target: P = { x: "1", y: "2", z: "3" };
function set(axis: "x" | "y" | "z", v: string) { target = { ...target, [axis]: v }; }
set("y", "9");
console.log(target.x, target.y, target.z);
