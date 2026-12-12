class Record:
    __slots__ = ("id", "flags", "x", "y", "next")

    def __init__(self, id, flags, x, y, nxt):
        self.id = id
        self.flags = flags
        self.x = x
        self.y = y
        self.next = nxt


N = 500000
items = []
prev = None
for i in range(N):
    r = Record(i, i & 255, i * 0.5, i * 0.25, prev)
    items.append(r)
    prev = r

total = 0
for r in items:
    total += r.id + r.flags + int(r.x) + int(r.y)
print(f"{len(items)} {total}")
