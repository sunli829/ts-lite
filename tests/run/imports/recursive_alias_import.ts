// Self-referencing object aliases of an imported module, imported statically
// and dynamically: their code is that module's.
import { demo, kids } from "./modules/rec_alias_lib";
console.log(demo(), kids());
import("./modules/rec_alias_lib").then((m) => console.log(m.demo(), m.kids()));
