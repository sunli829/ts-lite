type P = "linux" | "macos";
function f(s: string): P | null {
  if (s === "linux") return s;
  return null;
}
function g(s: string): P | null {
  if (s === "linux" || s === "macos") return s;
  return null;
}
const o = { platform: "linux" as string };
function h(): P | null {
  if (o.platform === "macos" || o.platform === "linux") return o.platform;
  return null;
}
console.log(f("linux"), g("macos"), h());
function k(s: string, n: number): string {
  if (s === "linux") {
    let t = s;
    t = "other";
    s = s + "!";
    const arr = [s];
    arr.push("x");
    return t + s + arr.join();
  }
  if (n === 3) {
    let m = n;
    m = 4.5;
    return String(m + n);
  }
  return s;
}
console.log(k("linux", 0), k("a", 3), k("b", 1));
