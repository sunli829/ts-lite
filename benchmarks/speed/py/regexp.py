import re
import sys
import time


def main():
    t0 = time.perf_counter()
    levels = ["INFO", "WARN", "ERROR"]
    lines = []
    for i in range(1000):
        if i % 10 == 9:
            lines.append(f"corrupt line #{i}")
        else:
            lines.append(f"[2026-12-12] {levels[i % 3]} user=u{i % 250} ms={(i * 17) % 500}")

    pat = re.compile(r"^\[(\d{4}-\d{2}-\d{2})\]\s+(INFO|WARN|ERROR)\s+user=(\w+)\s+ms=(\d+)$")
    matched = 0
    errors = 0
    total_ms = 0

    for _ in range(50):
        for line in lines:
            m = pat.match(line)
            if m is not None:
                matched += 1
                if m.group(2) == "ERROR":
                    errors += 1
                total_ms += int(m.group(4))

    print(f"{matched} {errors} {total_ms}")
    sys.stderr.write(f"run {(time.perf_counter() - t0) * 1000:.2f} ms\n")


if __name__ == "__main__":
    main()
