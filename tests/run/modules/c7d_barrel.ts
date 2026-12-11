import { twice } from "./c7d_leaf";

export * from "./c7d_leaf";
export { default as addHundred, shadowed as leafVal } from "./c7d_leaf";
export * as leafNs from "./c7d_leaf";
export { default } from "./c7d_def_expr";

export const shadowed = 555;

export function localHelper(): number {
  return twice(3);
}
