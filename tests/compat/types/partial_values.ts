// nsh-core/nshs#58
type Lang = "en" | "zh" | "fr";
type Names = Partial<Record<Lang, string>>;
const upper = (s: string): string => s.toUpperCase();
interface State { names: Names; counts?: { a?: number; b?: number }; both: { x?: number; y: number | undefined } }
type Props = { titles: Names; readonly deep: Readonly<{ sizes?: { s?: number; m?: number } }> };
function all(names: Names): string[] { return Object.values(names).map(upper); }
console.log(all({ en: "a", fr: "c" }).join(), all({}).length);
const state: State = { names: { zh: "z" }, counts: { b: 2 }, both: { y: undefined } };
console.log(Object.values(state.names).map((n) => n.length).join());
if (state.counts) console.log(Object.values(state.counts).reduce((a, b) => a + b, 0));
const both = Object.values(state.both); let first = both[0]; first = undefined; console.log(both.length, first);
const show = (p: Props): string => Object.entries(p.titles).map(([k, v]) => k + upper(v)).join() + Object.values(p.deep.sizes!).length;
console.log(show({ titles: { en: "x", zh: "y" }, deep: { sizes: { m: 1 } } }));
class Store { drafts: { [K in Lang]?: number } = {}; total(): number { return Object.values(this.drafts).reduce((a, b) => a + b, 0); } }
const store = new Store(); store.drafts.en = 2; store.drafts.fr = 5; console.log(store.total());
type Of<K extends string, V> = { [P in K]?: V };
const sizes: Of<"s" | "m", number> = { s: 1.5 };
for (const [k, v] of Object.entries(sizes)) console.log(k, v.toFixed(2));
interface More extends State { extra: number }
const more: More = { ...state, extra: 1 };
const later = () => Object.values(more.names).map(upper).join();
console.log(later());
function inner(opt?: Names): number { if (!opt) return -1; return [1].map(() => Object.values(opt).map(upper).length)[0]; }
console.log(inner(), inner({ en: "q" }));
const flags: Partial<Record<Lang, boolean | null>> = { en: null, zh: true };
for (const v of Object.values(flags)) console.log(v === null ? "null" : v);
