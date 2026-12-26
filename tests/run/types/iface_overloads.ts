// Interface methods with several signatures: a call is checked against the
// first matching one and has its return type.
interface Emitter {
  on(event: "num", cb: (n: number) => void): string;
  on(event: "text", cb: (s: string) => void): string;
  send(x: number): number;
  send(x: string, times: number): string;
}
class Impl implements Emitter {
  on(event: "num" | "text", cb: ((n: number) => void) | ((s: string) => void)): string {
    return `on ${event}`;
  }
  send(x: number): number;
  send(x: string, times: number): string;
  send(x: number | string, times?: number): number | string {
    return typeof x === "number" ? x * 2 : x.repeat(times ?? 1);
  }
}
const em: Emitter = new Impl();
console.log(em.on("num", (n) => console.log(n + 1)), em.on("text", (s) => console.log(s.length)));
const doubled: number = em.send(21);
const repeated: string = em.send("ab", 3);
console.log(doubled, repeated);
