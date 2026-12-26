type Mark = "bold" | "link";
interface Item<T extends string> { value: T }
const MARKS: Item<Mark>[] = [{ value: "bold" }, { value: "link" }];
const all = MARKS as Item<"bold">[];
try { for (const m of all) console.log(m.value); } catch (e) { console.log("TypeError?", e instanceof TypeError); }
