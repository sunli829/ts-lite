export type Easing = "linear" | "ease";
export const Easing = { linear: "linear" as Easing, ease: "ease" as Easing };
export interface Box { v: number }
export function Box(v: number): Box {
  return { v };
}
