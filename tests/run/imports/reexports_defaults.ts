// Export aliases, re-exports, export * [as ns] from, and anonymous export default.

import leafDefault, {
  shadowed as leafShadowed,
  twice,
  Container,
  Shade,
  getLocalShadowed,
  type Duo,
} from "./modules/reexport_leaf";
import Greeter from "./modules/default_class";
import cfg from "./modules/default_expr";
import mul from "./modules/default_arrow";
import barrelDefault, {
  addHundred,
  leafVal,
  leafNs,
  shadowed as barrelShadowed,
  localHelper,
} from "./modules/reexport_barrel";
import * as B from "./modules/reexport_barrel";
import answer, * as All from "./modules/reexport_all";

// 1. Export aliases & local shadowing isolation.
const duo: Duo = { a: 3, b: 4 };
const box = new Container(7);
console.log(
  "leaf:",
  leafShadowed,
  getLocalShadowed(),
  twice(5),
  box.v,
  duo.a + duo.b,
  Shade.Blue,
  leafDefault(23),
);

// 2. Anonymous export default: class, object expression, arrow function.
const g: Greeter = new Greeter("ts-lite");
console.log("defaults:", g.greet(), cfg.label, cfg.count, mul(6, 7));

// 3. Named re-exports, default re-exports, export * as ns, override of export *.
const nsBox: leafNs.Container = new leafNs.Container(11);
const nsDuo: leafNs.Duo = { a: 8, b: 9 };
console.log(
  "barrel:",
  addHundred(5),
  leafVal,
  barrelShadowed,
  localHelper(),
  barrelDefault.label,
  barrelDefault.count,
  leafNs.twice(4),
  nsBox.v,
  nsDuo.a + nsDuo.b,
  leafNs.Shade.Red,
);

// 4. Namespace import accessing re-exported namespaces, aliases, default.
const bBox: B.leafNs.Container = new B.leafNs.Container(13);
console.log(
  "ns:",
  B.shadowed,
  B.leafVal,
  B.leafNs.twice(6),
  bBox.v,
  B.default.count,
  B.leafNs.default(1),
);

// 5. Multi-hop transitive export * and `export { x as default }`.
console.log(
  "transitive:",
  answer,
  All.default,
  All.twice(9),
  All.addHundred(2),
  All.leafNs.shadowed,
  All.cfgFromBarrel.label,
  All.cfgFromBarrel.count,
);
