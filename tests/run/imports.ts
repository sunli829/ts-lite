// Imports between TS files (the imported files are in `modules/`).

import origin, { make, count, Vec, Axis, type Point } from "./modules/geometry";
import * as M from "./modules/math";
import { square as sq } from "./modules/math";
import type { Num } from "./modules/math";

print("main");
const v = make(3, 4);
const p: Point = v;
const o: Vec = origin();
const n: Num = M.square(2) + sq(3) + M.PI;
print("" + v.len2() + " " + p.x + " " + o.y + " " + count() + " " + Axis.Y + " " + n);
