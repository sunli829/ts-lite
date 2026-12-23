type BCR = number | { topLeft?: number; topRight?: number; bottomRight?: number; bottomLeft?: number };
const tip = { topLeft: 3, topRight: 3 };
let stacked = false;
const c: BCR = stacked ? 0 : tip;
const d: BCR = tip;
const e: { r?: BCR } = { r: stacked ? 0 : tip };
console.log(typeof c === "number" ? c : c.topLeft, typeof d === "number" ? 0 : d.bottomLeft, e.r);
