// A type and a value of one name (`type Easing` and `const Easing`,
// `interface Box` and `function Box`), imported by name and through a
// namespace; a type assertion's literal type is kept in an object literal.
import { Easing, Box } from "./modules/same_name_lib";
import * as L from "./modules/same_name_lib";
const e: Easing = Easing.ease;
const f: L.Easing = L.Easing.linear;
const b: Box = Box(3);
console.log(e, f, b.v);
type Dir = "up" | "down";
const moves = { first: "up" as Dir };
const d: Dir = moves.first;
console.log(d);
