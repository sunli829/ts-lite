type Person = { id: number; name: string };
const ps: Person[] = [{ id: 2, name: "b" }, { id: 10, name: "a" }, { id: 1, name: "c" }];
function sortBy(key: keyof Person) {
  return [...ps].sort((a, b) => (a[key] < b[key] ? -1 : a[key] > b[key] ? 1 : 0)).map((p) => p.id).join(",");
}
console.log(sortBy("id"), sortBy("name"));
