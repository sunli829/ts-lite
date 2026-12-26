// `import("./m")`: a promise of the module's namespace object; a module
// namespace as a value.
import * as Lib from "./modules/dyn_lib";
function lazy<T>(load: () => Promise<T>): () => Promise<T> {
  return load;
}
const screen = lazy(() => import("./modules/dyn_lib").then((m) => m.Comp));
screen().then((c) => console.log(c()));
import("./modules/dyn_lib").then((m) => console.log(m.n, m.default()));
const lib = Lib;
console.log(lib.n);
