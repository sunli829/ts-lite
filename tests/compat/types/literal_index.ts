// nsh-core/nshs#67
const host = (lang: string): string | undefined => ({ "zh-rCN": "qq.com", "ko-KR": "kakaogames" })[lang];
console.log(host("ko-KR"), host("en"));

const o = { a: 1, b: "x" };
const sp = (k: string) => ({ ...o, c: true })[k];
const num = (i: number): string => ({ 1: "one", 2: "two" })[i] ?? "many";
console.log(sp("c"), sp("b"), sp("q"), num(2), num(9));
export {};
