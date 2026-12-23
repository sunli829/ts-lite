type Mark = "bold" | "italic" | "link";
interface Item<T extends string> { value: T; label: string }
const MARKS: Item<Mark>[] = [{ value: "bold", label: "B" }, { value: "link", label: "L" }, { value: "italic", label: "I" }];
const one = MARKS[0] as Item<Exclude<Mark, "link">>;
console.log(one.value);
const KEY = MARKS.filter((m) => m.value !== "link") as Item<Exclude<Mark, "link">>[];
const keys = KEY.map((m) => m.value).filter((m) => m !== "bold");
const table: Record<Exclude<Mark, "link">, string> = { bold: "b", italic: "i" };
console.log(keys.join(), keys.map((k) => table[k]).join());
