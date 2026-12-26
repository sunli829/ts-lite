const { promise, resolve } = Promise.withResolvers<number>();
setTimeout(() => resolve(42), 5);
const r2 = Promise.withResolvers<string>();
r2.reject(new RangeError("nope"));
r2.promise.catch((e) => { console.log("rejected:", e.message); return ""; });
promise.then((v) => console.log("resolved:", v));

const root = new SyntaxError("bad token");
const e = new Error("bad config", { cause: root });
console.log(e.message, e.cause instanceof SyntaxError, e.cause === root);
const plain = new TypeError("t");
console.log(plain.cause === undefined, new Error("n", { cause: 5 }).cause);
const agg = new AggregateError([root], "many", { cause: "why" });
console.log(agg.cause, agg.errors.length);
console.log(new Error("outer", { cause: new Error("inner") }));
console.log(new Error("v", { cause: { code: 7 } }));
class AppError extends Error {
  constructor(msg: string, cause: Error) { super(msg, { cause }); }
}
console.log(new AppError("app", root).cause === root);
