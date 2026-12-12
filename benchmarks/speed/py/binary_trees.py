import sys
import time


class TreeNode:
    __slots__ = ("left", "right")

    def __init__(self, left, right):
        self.left = left
        self.right = right


def bottom_up(depth):
    if depth == 0:
        return TreeNode(None, None)
    return TreeNode(bottom_up(depth - 1), bottom_up(depth - 1))


def check(t):
    l = t.left
    r = t.right
    if l is not None and r is not None:
        return 1 + check(l) + check(r)
    return 1


def main():
    t0 = time.perf_counter()
    max_depth = 18
    print(f"stretch {check(bottom_up(max_depth + 1))}")
    long_lived = bottom_up(max_depth)
    for d in range(4, max_depth + 1, 2):
        iterations = 1 << (max_depth - d + 4)
        total = 0
        for _ in range(iterations):
            total += check(bottom_up(d))
        print(f"{iterations} trees of depth {d}: {total}")
    print(f"long lived {check(long_lived)}")
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
