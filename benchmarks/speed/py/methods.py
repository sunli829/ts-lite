import sys
import time


class Vec2:
    __slots__ = ("x", "y")

    def __init__(self, x, y):
        self.x = x
        self.y = y

    def get_x(self):
        return self.x

    def get_y(self):
        return self.y

    def dot(self, o):
        return self.get_x() * o.get_x() + self.get_y() * o.get_y()

    def scaled(self, k):
        return self.get_x() * k + self.get_y()


class Tagged(Vec2):
    __slots__ = ("tag",)

    def __init__(self, x, y, tag):
        super().__init__(x, y)
        self.tag = tag


def run(n):
    a = Vec2(1.5, 2.0)
    b = Tagged(0.5, 4.0, 7)
    t = 0.0
    for _ in range(n):
        t += a.dot(b) + b.scaled(0.25)
    return t


def fmt_num(v):
    return str(int(v)) if v.is_integer() else repr(v)


def main():
    t0 = time.perf_counter()
    print(fmt_num(run(50000000)))
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
