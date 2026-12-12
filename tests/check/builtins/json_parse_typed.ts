interface M { f(): void }
const a = JSON.parse<M>("{}");
const c = JSON.parse<string | number>("1");
const d = JSON.parse<Record<string, number>>("{}");
const e = JSON.parse<number, string>("1");
