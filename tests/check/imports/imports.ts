import { f, g } from "./modules/lib";
import d from "./modules/lib";
import { h } from "./modules/missing";
const x: string = f();
export { noSuchLocal as renamed };
export { noSuchExport } from "./modules/lib";
export * from "./modules/missing2";
export * as badNs from "./modules/missing3";
import { f as leaked } from "./modules/reexport_private";
