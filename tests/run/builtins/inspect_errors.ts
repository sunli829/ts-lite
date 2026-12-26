// Own properties and causes of errors in `console.log`, nested ones indented.
class HttpError extends Error { status = 404; constructor(m: string) { super(m); this.name = "HttpError"; } }
const e = new HttpError("nope"); e.stack = "HttpError: nope\n    at x"; console.log(e); console.log({ e });
const c: any = new Error("out", { cause: "why" }); c.stack = "Error: out\n    at y"; c.code = "E1"; console.log(c);
const d: any = new Error("deep", { cause: new HttpError("inner") }); d.stack = "Error: deep\n    at z"; d.cause.stack = "HttpError: inner\n    at w"; d.list = [{ a: { b: { c: 1 } } }]; console.log({ d });
