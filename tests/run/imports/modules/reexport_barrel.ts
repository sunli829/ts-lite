import { twice } from "./reexport_leaf";

export * from "./reexport_leaf";
export { default as addHundred, shadowed as leafVal } from "./reexport_leaf";
export * as leafNs from "./reexport_leaf";
export { default } from "./default_expr";

export const shadowed = 555;

export function localHelper(): number {
  return twice(3);
}
