ints = [i & 1023 for i in range(4000000)]
floats = [(i & 255) * 0.5 for i in range(2000000)]
bs = bytearray(i & 255 for i in range(8000000))

total = sum(ints) + sum(int(x) for x in floats) + sum(bs)
print(total)
