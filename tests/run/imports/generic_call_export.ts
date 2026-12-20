// Inferring a generic call resolves the signature's types in the declaring
// module (`Component` and `Options` are not exported).
import { mount, start } from "./modules/mount_lib";
console.log(mount(() => "abcd"), start(1, { initial: 2 }), start("a", {}));
