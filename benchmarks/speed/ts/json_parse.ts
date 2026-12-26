// Typed JSON serialization and parsing on structured nested records.
interface LineItem {
  sku: string;
  qty: number;
  price: number;
}

interface Order {
  id: number;
  customer: string;
  active: boolean;
  items: LineItem[];
}

function buildJson(count: number): string {
  const parts: string[] = [];
  for (let i: number = 0; i < count; i++) {
    const active = i % 2 == 0 ? "true" : "false";
    parts.push(
      `{"id":${i},"customer":"user_${i}","active":${active},"items":[` +
        `{"sku":"A-${i}","qty":${(i % 5) + 1},"price":${(i % 100) + 0.5}},` +
        `{"sku":"B-${i}","qty":${(i % 3) + 1},"price":${(i % 50) + 0.25}}]}`,
    );
  }
  return "[" + parts.join(",") + "]";
}

const payload = buildJson(500);
let sumIds: number = 0;
let sumQty: number = 0;
let sumPrice = 0.0;
for (let r: number = 0; r < 40; r++) {
  const orders = JSON.parse<Order[]>(payload);
  for (let i: number = 0; i < orders.length; i++) {
    const o = orders[i];
    sumIds += o.id;
    if (o.active) {
      for (let j: number = 0; j < o.items.length; j++) {
        const it = o.items[j];
        sumQty += it.qty;
        sumPrice += it.price * (it.qty);
      }
    }
  }
}
print(`${sumIds} ${sumQty} ${sumPrice.toFixed(2)}`);
