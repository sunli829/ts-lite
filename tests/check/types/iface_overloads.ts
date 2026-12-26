// Calls of overloaded interface methods match one signature.
interface Emitter {
  send(x: number): number;
  send(x: string, times: number): string;
}
function use(em: Emitter): void {
  em.send(true);
  const n: number = em.send("a", 2);
  em.send("a");
}
