// `toLocaleDateString` / `toLocaleTimeString` / `toLocaleString` in the
// `en-US` format (local time is UTC).
const d = new Date("2026-12-10T08:05:09Z");
const pm = new Date("2026-03-01T15:30:00Z");
console.log(d.toLocaleDateString("en-US", { month: "long", day: "numeric", year: "numeric" }));
console.log(d.toLocaleDateString());
console.log(d.toLocaleDateString("en-US", { weekday: "long", month: "long", day: "numeric", year: "numeric" }));
console.log(d.toLocaleDateString("en-US", { month: "short", day: "numeric" }));
console.log(d.toLocaleDateString("en-US", { month: "long", year: "numeric" }));
console.log(d.toLocaleDateString("en-US", { month: "2-digit", day: "2-digit", year: "2-digit" }));
console.log(d.toLocaleDateString("en-US", { weekday: "short" }));
console.log(d.toLocaleTimeString(), pm.toLocaleTimeString());
console.log(pm.toLocaleTimeString("en-US", { hour: "numeric", minute: "2-digit" }));
console.log(pm.toLocaleTimeString("en-US", { hour12: false }));
console.log(d.toLocaleString(), pm.toLocaleString());
console.log(new Date(NaN).toLocaleDateString());
