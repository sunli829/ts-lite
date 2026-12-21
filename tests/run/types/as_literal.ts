// `as` to literal types of the value's type: the same value, unchecked.
type Kind = "hashtag" | "mention";
const KINDS: Record<Kind, number> = { hashtag: 1, mention: 2 };
const list = Object.keys(KINDS) as Kind[];
const first: Kind = list[0];
console.log(first, list.length);
const m = /(\w+) (class|interface)/.exec("a interface")!;
const kind = m[2] as "interface" | "class";
console.log(kind === "interface" ? "I" : "C");
function os(): string { return "macos"; }
const p = os() as "macos";
console.log(p);
const r: readonly Kind[] = ["mention"] as string[] as readonly Kind[];
console.log(r[0]);
