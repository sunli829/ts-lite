import sys
import time


class Rect:
    __slots__ = ("w", "h")

    def __init__(self, w, h):
        self.w = w
        self.h = h

    def area(self):
        return self.w * self.h


class Circle:
    __slots__ = ("r",)

    def __init__(self, r):
        self.r = r

    def area(self):
        return 3.0 * self.r * self.r


def total(shapes, rounds):
    t = 0.0
    for _ in range(rounds):
        for s in shapes:
            t += s.area()
    return t


def compose(f, g):
    return lambda x: g(f(x))


def closures(n):
    inc = lambda x: x + 1
    mask = lambda x: (x * 3) & 1023
    h = compose(inc, mask)
    acc = 0
    for i in range(n):
        acc = h(acc + i)
    return acc


def fmt_num(v):
    return str(int(v)) if v.is_integer() else repr(v)


def main():
    t0 = time.perf_counter()
    shapes = [Rect(float(i), 2.0) if i % 2 == 0 else Circle(float(i)) for i in range(100)]
    print(fmt_num(total(shapes, 100000)))
    print(closures(10000000))
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
