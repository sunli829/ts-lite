type User = { kind: "user"; text: string };
type DateRow = { kind: "date"; label: string };
type Row = User | DateRow;
const rows: Row[] = [{ kind: "user", text: "hi" }, { kind: "date", label: "today" }];
function userRow(item: () => User) { return item().text.toUpperCase(); }
for (const r of rows) {
  const item = () => r;
  if (r.kind === "user") console.log(userRow(item as () => User));
}
const r1: () => Row = () => rows[1];
const bad = r1 as () => User;
try { console.log(bad().kind); } catch (e) { console.log("TypeError?", e instanceof TypeError); }
