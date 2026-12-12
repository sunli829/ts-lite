import sys
import time


def sieve(n):
    flags = bytearray(b"\x01") * (n + 1)
    count = 0
    for i in range(2, n + 1):
        if flags[i] == 1:
            count += 1
            for j in range(i * 2, n + 1, i):
                flags[j] = 0
    return count


def main():
    t0 = time.perf_counter()
    print(sieve(20000000))
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
