// nsh-core/nshs#51
class Pen {
  at: [number, number] = [0, 0];
  alpha = 1;
  restore(k: { at: [number, number]; alpha: number }): void {
    [this.at, this.alpha] = [k.at, k.alpha];
  }
}
const pen = new Pen();
pen.restore({ at: [1, 2], alpha: 0.5 });
console.log(pen.at.join(), pen.alpha);

{
  class P { at: [number, number] = [0, 0]; s = ""; mode: "a" | "b" = "a"; v?: number; next: P | null = null; }
  const w = new P(), z = new P();
  [w.at, w.s] = [[1, 2], "k"];
  [w.mode, w.v] = ["b", 4];
  [w.s, z.s] = [z.s, w.s];
  [w.next, w.v] = [z, undefined];
  console.log(JSON.stringify(w), z.s);
  const bag: Record<string, unknown> = {};
  [bag["x"], bag["y"]] = [1, "q"];
  console.log(JSON.stringify(bag));
  const arr = [3, 1, 2];
  [arr[0], arr[2]] = [arr[2], arr[0]];
  console.log(arr.join());
}

function move(o: { x: number; y: string } | undefined): void {
  if (!o) return;
  [o.x, o.y] = [1, "s"];
  console.log(JSON.stringify(o));
}
move({ x: 0, y: "" });
export {};
