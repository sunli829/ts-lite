import json
import sys
import time


def build_json(count):
    parts = []
    for i in range(count):
        active = "true" if i % 2 == 0 else "false"
        parts.append(
            f'{{"id":{i},"customer":"user_{i}","active":{active},"items":['
            f'{{"sku":"A-{i}","qty":{(i % 5) + 1},"price":{(i % 100) + 0.5}}},'
            f'{{"sku":"B-{i}","qty":{(i % 3) + 1},"price":{(i % 50) + 0.25}}}]}}'
        )
    return "[" + ",".join(parts) + "]"


def main():
    t0 = time.perf_counter()
    payload = build_json(500)
    sum_ids = 0
    sum_qty = 0
    sum_price = 0.0
    for _ in range(40):
        orders = json.loads(payload)
        for o in orders:
            sum_ids += o["id"]
            if o["active"]:
                for it in o["items"]:
                    q = it["qty"]
                    sum_qty += q
                    sum_price += it["price"] * q
    print(f"{sum_ids} {sum_qty} {sum_price:.2f}")
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
