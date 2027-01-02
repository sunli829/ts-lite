// What a variable had before the call that was to give it a new value failed,
// read in the `catch` and after it, with the collector running in the call.
export {};
function fail(what: string): any {
  const made = [what + "!", what + "?"];
  throw new Error(made.join(" "));
}
function wrapped(): any {
  let x: any = { a: 1 };
  try {
    x = fail("one");
  } catch (e) {
    x = [x, (e as Error).message];
  }
  return x;
}
function text(n: number): string {
  let s = "text " + n;
  try {
    s = fail("two");
  } catch {
    s = s + " kept";
  } finally {
    s += " finally";
  }
  return s;
}
class Node1 {
  n: number;
  next: Node1 | null;
  constructor(n: number, next: Node1 | null) {
    this.n = n;
    this.next = next;
  }
  step(): Node1 {
    if (this.n % 3 === 0) fail("three");
    return new Node1(this.n + 1, this);
  }
}
function steps(): number[] {
  let at = new Node1(1, null);
  const seen: number[] = [];
  for (let i = 0; i < 6; i++) {
    try {
      at = at.step();
    } catch {
      at = new Node1(at.n + 1, at);
      seen.push(-1);
    }
    seen.push(at.n);
  }
  while (at.next !== null) at = at.next;
  seen.push(at.n);
  return seen;
}
const calls: any = { fail };
function throughAny(): any {
  let x: any = 0.5;
  try {
    x = calls.fail("four");
  } catch (e) {
    x = [x];
  }
  return x;
}
async function awaited(): Promise<any> {
  let x: any = ["first"];
  try {
    x = await Promise.reject(new Error("five"));
  } catch (e) {
    x = [...x, (e as Error).message];
  }
  return x;
}
console.log(wrapped(), text(1), steps(), throughAny());
awaited().then((x) => console.log(x));
