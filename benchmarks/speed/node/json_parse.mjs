import { performance } from "node:perf_hooks";

function buildJson(count) {
  const parts = [];
  for (let i = 0; i < count; i++) {
    const active = i % 2 === 0 ? "true" : "false";
    parts.push(
      `{"id":${i},"customer":"user_${i}","active":${active},"items":[` +
        `{"sku":"A-${i}","qty":${(i % 5) + 1},"price":${(i % 100) + 0.5}},` +
        `{"sku":"B-${i}","qty":${(i % 3) + 1},"price":${(i % 50) + 0.25}}]}`,
    );
  }
  return "[" + parts.join(",") + "]";
}

const t0 = performance.now();
const payload = buildJson(500);
let sumIds = 0;
let sumQty = 0;
let sumPrice = 0.0;
for (let r = 0; r < 40; r++) {
  const orders = JSON.parse(payload);
  for (let i = 0; i < orders.length; i++) {
    const o = orders[i];
    sumIds = (sumIds + o.id) | 0;
    if (o.active) {
      for (let j = 0; j < o.items.length; j++) {
        const it = o.items[j];
        sumQty = (sumQty + it.qty) | 0;
        sumPrice += it.price * it.qty;
      }
    }
  }
}
console.log(`${sumIds} ${sumQty} ${sumPrice.toFixed(2)}`);
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
