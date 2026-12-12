import asyncio


async def waiter(fut, add):
    v = await fut
    return v + add


async def main():
    N = 50000
    loop = asyncio.get_running_loop()
    futs = []
    tasks = []
    for i in range(N):
        f = loop.create_future()
        futs.append(f)
        tasks.append(asyncio.create_task(waiter(f, i & 7)))

    for i in range(N):
        futs[i].set_result(i)

    total = 0
    for t in tasks:
        total += await t
    print(f"{N} {total}")


asyncio.run(main())
