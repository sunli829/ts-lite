import asyncio
import sys
import time


async def step1(x):
    return (x * 3 + 1) & 0x3FFFFFFF


async def step2(x):
    a = await step1(x)
    return (a ^ (a >> 3)) & 0x3FFFFFFF


async def step3(x):
    b = await step2(x)
    return (b + (x & 15)) & 0x3FFFFFFF


async def run():
    acc = 0
    for i in range(20000):
        acc = (acc + await step3(i)) & 0x3FFFFFFF
    print(acc)


def main():
    t0 = time.perf_counter()
    asyncio.run(run())
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
