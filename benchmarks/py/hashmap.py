import sys
import time


def main():
    t0 = time.perf_counter()
    n = 50000
    keys = [f"key_{i}" for i in range(n)]

    m = {}
    for i in range(n):
        m[keys[i]] = i * 3

    total = 0
    for r in range(4):
        for k in keys:
            v = m.get(k)
            if v is not None:
                nxt = (v + r + 1) & 0x3FFFFFFF
                m[k] = nxt
                total = (total + nxt) & 0x3FFFFFFF

    for i in range(0, n, 3):
        m.pop(keys[i], None)

    remaining = 0
    for k in keys:
        if k in m:
            remaining += 1

    print(f"{len(m)} {remaining} {total}")
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
