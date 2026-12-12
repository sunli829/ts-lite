import sys
import time


class Vec2:
    __slots__ = ("x", "y")

    def __init__(self, x, y):
        self.x = x
        self.y = y


def add(a, b):
    return Vec2(a.x + b.x, a.y + b.y)


def scale(v, k):
    return Vec2(v.x * k, v.y * k)


def run(n):
    acc = 0.0
    for i in range(n):
        f = float(i & 255)
        a = Vec2(f, f * 0.5)
        b = Vec2(1.25, 2.5)
        c = scale(add(a, b), 0.5)
        acc += c.x + c.y
    return acc


def main():
    t0 = time.perf_counter()
    print(f"{run(5000000):.2f}")
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
