// A JSON file imported as a module: its value is the default export (as
// tsc's `resolveJsonModule`).
import data from "./modules/data.json";
console.log(data.dark.card.shadow, data.dark.n + 1, data.list.length, data.flag);
