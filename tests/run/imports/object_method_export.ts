// An object type with methods resolves its member types where it is
// written (`Out` is not exported).
import { api } from "./modules/object_method_lib";
console.log(api.run().code, api.twice(api.run()).code);
