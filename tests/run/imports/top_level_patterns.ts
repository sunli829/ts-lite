// Top-level destructuring declares module variables (seen by functions,
// exported, and per module).
import { info, low } from "./modules/pattern_lib";
const [first, ...others] = [1, 2, 3];
const { x, y } = { x: 10, y: 20 };
function show(): string { return `${first} ${others.length} ${x + y}`; }
console.log(info(), low, show());
