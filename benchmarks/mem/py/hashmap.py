N = 200000
m = {}
for i in range(N):
    m[f"key_{i}_val"] = i

total = 0
for i in range(N):
    v = m.get(f"key_{i}_val")
    if v is not None:
        total += v
print(f"{len(m)} {total}")
