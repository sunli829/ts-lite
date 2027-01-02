// Only the mixed re-export runs its module and that module's dependencies.
export { type Never as Renamed } from "./modules/type_only_never";
export { type Always, first } from "./modules/type_only_always";
console.log("main");
