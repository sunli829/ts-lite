// A generic interface method resolves its signature's types in the
// declaring module (`Spec` is not exported).
import { platform } from "./modules/generic_method_lib";
console.log(platform.select({ value: 3 }) + 1, platform.select({ value: "s" }).length);
