import sys
import time


def mandelbrot(size):
    count = 0
    inv_size = 2.0 / size
    for y in range(size):
        ci = inv_size * y - 1.0
        for x in range(size):
            cr = inv_size * x - 1.5
            zr = 0.0
            zi = 0.0
            i = 0
            while i < 50 and zr * zr + zi * zi <= 4.0:
                t = zr * zr - zi * zi + cr
                zi = 2.0 * zr * zi + ci
                zr = t
                i += 1
            if i == 50:
                count += 1
    return count


def main():
    t0 = time.perf_counter()
    print(mandelbrot(1600))
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
