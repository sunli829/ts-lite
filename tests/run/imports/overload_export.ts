// Generic overload signatures resolve their types in the declaring module
// (`Options` and `Label` are not exported).
import { describe, Store } from "./modules/overload_lib";
console.log(describe(1).text, describe<string>().text);
const s = new Store(5);
console.log(s.label().text, s.label("t").text);
