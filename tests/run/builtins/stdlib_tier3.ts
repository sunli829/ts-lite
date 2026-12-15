// Tier 3 built-ins & stdlib completeness tests.

// 1. PromiseSettledResult<T> discriminated union narrowing
async function testSettled(): Promise<void> {
  const arr = await Promise.allSettled([
    Promise.resolve(10),
    Promise.reject<number>(new Error("fail")),
  ]);
  const out: string[] = [];
  for (const r of arr) {
    if (r.status === "fulfilled") {
      out.push("ok:" + (r.value + 5));
    } else {
      out.push("err:" + r.reason.message);
    }
  }
  const tup = await Promise.allSettled([
    Promise.resolve("hi"),
    Promise.reject<boolean>(new Error("boom")),
  ]);
  const t0 = tup[0];
  const t1 = tup[1];
  const s0 = t0.status === "fulfilled" ? String(t0.value).toUpperCase() : t0.reason.message;
  const s1 = t1.status === "rejected" ? t1.reason.message : "" + t1.value;
  console.log("settled:" + out.join(",") + "|" + s0 + "," + s1);
}

// 2. Map & Set constructors from any Iterable
function* genNums(): Generator<number> {
  yield 10;
  yield 20;
  yield 10;
}
function* genPairs(): Generator<[string, number]> {
  yield ["a", 1];
  yield ["b", 2];
}
class RangeIter {
  constructor(private n: number) {}
  *[Symbol.iterator](): Generator<number> {
    for (let i = 1; i <= this.n; i++) {
      yield i;
    }
  }
}
const s1 = new Set<number>([1, 2]);
const s2 = new Set(s1);
const s3 = new Set(genNums());
const s4 = new Set("abca");
const s5 = new Set(new RangeIter(3));
const m1 = new Map<string, number>([["x", 9]]);
const m2 = new Map(m1);
const m3 = new Map(genPairs());
console.log(
  "coll:" +
    [...s2].join(",") +
    "|" +
    [...s3].join(",") +
    "|" +
    [...s4].join(",") +
    "|" +
    [...s5].join(",") +
    "|" +
    m2.get("x") +
    "|" +
    m3.get("a") +
    "," +
    m3.get("b"),
);

// 3. Record<number, T> and numeric index signatures
const numRec: Record<number, string> = { 1: "one", 2: "two" };
const k3: number = 3;
numRec[k3] = "three";
const has2 = 2 in numRec;
delete numRec[1];
const has1 = Object.hasOwn(numRec, 1);
const has3 = Object.hasOwn(numRec, 3);
const idxSig: { [k: number]: i32 } = { [10]: 100 };
const mixedRec: Record<string | number, number> = { a: 1, 2: 20 };
console.log(
  "rec:" +
    numRec[2] +
    "," +
    numRec[3] +
    "," +
    has2 +
    "," +
    has1 +
    "," +
    has3 +
    "," +
    idxSig[10] +
    "," +
    mixedRec["a"] +
    "," +
    mixedRec[2],
);

// 4. JSON.stringify (replacer & toJSON) and JSON.parse (reviver)
class Secret {
  constructor(
    public pub: string,
    private hidden: number,
  ) {}
  toJSON(): { pub: string; tag: string } {
    return { pub: this.pub, tag: "S" + this.hidden };
  }
}
class KeyAware {
  toJSON(key: string): string {
    return "key=" + key;
  }
}
const literalWithToJson = {
  x: 1,
  toJSON(): string {
    return "lit";
  },
};
const d0 = new Date(0);
const jToJson = JSON.stringify({
  s: new Secret("hi", 7),
  k: new KeyAware(),
  l: literalWithToJson,
  d: d0,
  arr: [new Secret("a", 1)],
});
const jAllow = JSON.stringify({ c: 3, a: 1, b: 2 }, ["b", "a", "b"]);
const jRepFn = JSON.stringify(
  { keep: 2, drop: 9, nested: { keep: 3, drop: 8 }, arr: [1, 2, 3] },
  (k: string, v: any): any => {
    if (k === "drop") {
      return undefined;
    }
    if (typeof v === "number") {
      return (v as number) * 10;
    }
    return v;
  },
);
const revived: any = JSON.parse(
  '{"a":1,"skip":2,"sub":{"b":3,"skip":4},"arr":[5,6]}',
  (k: string, v: any): any => {
    if (k === "skip") {
      return undefined;
    }
    if (typeof v === "number") {
      return (v as number) + 100;
    }
    return v;
  },
);
console.log("json_tojson:" + jToJson);
console.log("json_allow:" + jAllow);
console.log("json_repfn:" + jRepFn);
console.log("json_rev:" + JSON.stringify(revived) + "|" + revived.a + "|" + revived.sub.b);

// 5. Array.prototype.concat with single values mixed with arrays
const c1 = [1, 2].concat(3, [4, 5], 6);
const uVal: number | number[] = 7;
const uArr: number | number[] = [8, 9];
const c2 = [0].concat(uVal, uArr);
const c3 = [[1]].concat([[2], [3]]);
const c4 = [10, 20].concat();
console.log("concat:" + c1.join(",") + "|" + c2.join(",") + "|" + c3.length + ":" + c3[1][0] + "|" + c4.join(","));

// 6. BigInt.asIntN / BigInt.asUintN & ++ / --
let bi = 10n;
const post = bi++;
const pre = ++bi;
bi--;
console.log(
  "bigint:" +
    BigInt.asUintN(8, -1n) +
    "," +
    BigInt.asUintN(8, 256n) +
    "," +
    BigInt.asUintN(64, -1n) +
    "," +
    BigInt.asIntN(8, 127n) +
    "," +
    BigInt.asIntN(8, 128n) +
    "," +
    BigInt.asIntN(8, 255n) +
    "," +
    BigInt.asIntN(0, 5n) +
    "|" +
    post +
    "," +
    pre +
    "," +
    bi,
);

// 7. RegExp `d` flag (hasIndices / m.indices) & `y` flag in replace
const reD = /(?<word>[a-z]+)(\d+)?/d;
const md = reD.exec("123abc456")!;
const idx = md.indices!;
const idx0 = idx[0]!;
const idx1 = idx[1]!;
const idx2 = idx[2]!;
const idxW = idx.groups!["word"]!;
const md2 = reD.exec("123abc")!;
const idx2Missing = md2.indices![2];
console.log(
  "re_d:" +
    reD.hasIndices +
    "|" +
    idx0[0] +
    "-" +
    idx0[1] +
    "," +
    idx1[0] +
    "-" +
    idx1[1] +
    "," +
    idx2[0] +
    "-" +
    idx2[1] +
    "," +
    idxW[0] +
    "-" +
    idxW[1] +
    "|" +
    (idx2Missing === undefined),
);

const reY = /a/y;
reY.lastIndex = 2;
const ry1 = "bbaab".replace(reY, "[$&:$`]");
const li1 = reY.lastIndex;
const ry2 = "bbaab".replace(reY, "X");
const li2 = reY.lastIndex;
const ry3 = "bbaab".replace(reY, "Z");
const li3 = reY.lastIndex;
const ryG = "aaabaa".replace(/a/gy, "X");
console.log("re_y:" + ry1 + "@" + li1 + "|" + ry2 + "@" + li2 + "|" + ry3 + "@" + li3 + "|" + ryG);

testSettled();
