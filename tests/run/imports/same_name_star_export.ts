// A type and a value of one name through `export *`: both reach the importer.
import { Curve } from "./modules/same_name_barrel";

const c: Curve = "linear";
console.log(c, typeof Curve);
