// Overloads returning `void` of an implementation returning `any` without
// a `return` (as TypeScript allows), with callbacks typed by the overload.
class S {
  on(event: "start", listener: () => void): void;
  on(event: "result", listener: (e: { text: string; isFinal: boolean }) => void): void;
  on(...args: any[]): any {
    const f: any = args[1];
    if (args[0] === "result") f({ text: "hi", isFinal: true });
    else f();
  }
}
const s = new S();
s.on("result", ({ text, isFinal }) => console.log(text, isFinal));
s.on("start", () => console.log("started"));
function g(): any {}
console.log(g());
function later<R>(v: any): Promise<R> {
  return new Promise<R>((resolve, reject): void => {
    if (v === null) reject(new Error("none"));
    else resolve(v);
  });
}
await later<void>(1);
console.log("void resolved");
