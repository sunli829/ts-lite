import { square } from "./math";

export interface Point {
  x: number;
  y: number;
}
export class Vec implements Point {
  constructor(
    public x: number,
    public y: number,
  ) {}
  len2(): number {
    return square(this.x) + square(this.y);
  }
}
let made = 0;
export function make(x: number, y: number): Vec {
  made++;
  return new Vec(x, y);
}
export function count(): number {
  return made;
}
export enum Axis {
  X,
  Y,
}
export default function origin(): Vec {
  return make(0, 0);
}
print("geometry loaded");
