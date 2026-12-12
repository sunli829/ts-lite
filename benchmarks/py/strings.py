import sys
import time


def build(n):
    total = 0
    for i in range(n):
        s = f"item-{i}-{i * 7}"
        total += len(s)
    return total


def compare(n):
    words = [f"w{(i * 7919) % 1000}" for i in range(1000)]
    less = 0
    for _ in range(n):
        for i in range(1, 1000):
            if words[i - 1] < words[i]:
                less += 1
    return less


def main():
    t0 = time.perf_counter()
    print(build(1000000))
    print(compare(2000))
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
