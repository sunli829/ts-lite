import sys
import time


def a(i, j):
    return 1.0 / (((i + j) * (i + j + 1)) // 2 + i + 1)


def mul_av(v, av, n):
    for i in range(n):
        s = 0.0
        for j in range(n):
            s += a(i, j) * v[j]
        av[i] = s


def mul_atv(v, atv, n):
    for i in range(n):
        s = 0.0
        for j in range(n):
            s += a(j, i) * v[j]
        atv[i] = s


def mul_at_av(v, out, tmp, n):
    mul_av(v, tmp, n)
    mul_atv(tmp, out, n)


def spectral_norm(n):
    u = [1.0] * n
    v = [0.0] * n
    tmp = [0.0] * n
    for _ in range(10):
        mul_at_av(u, v, tmp, n)
        mul_at_av(v, u, tmp, n)
    v_bv = 0.0
    vv = 0.0
    for i in range(n):
        v_bv += u[i] * v[i]
        vv += v[i] * v[i]
    return (v_bv / vv) ** 0.5


def main():
    t0 = time.perf_counter()
    print(repr(spectral_norm(1000)))
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
