import sys
import time


def fib(n):
    return n if n < 2 else fib(n - 1) + fib(n - 2)


def fib_i32(n):
    return n if n < 2 else fib_i32(n - 1) + fib_i32(n - 2)


def fmt_num(v):
    return str(int(v)) if isinstance(v, float) and v.is_integer() else str(v)


def main():
    t0 = time.perf_counter()
    print(fmt_num(fib(32.0)))
    print(fib_i32(35))
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
