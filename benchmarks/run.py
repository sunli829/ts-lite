#!/usr/bin/env python3
"""Runs the benchmarks with ts-lite (JIT and interpreter) and Go.

Usage: python benchmarks/run.py [name ...] [--runs N]

Each benchmark exists as `ts/<name>.ts` and `go/<name>.go`; both print the
same results. Times are measured inside the programs (`tsl run --time` and
the Go programs' own timer), so process startup is not included; the best
of N runs is reported. The outputs of all three must be equal.
"""

import pathlib
import re
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent
REPO = ROOT.parent
EXE = ".exe" if sys.platform == "win32" else ""


def run(cmd):
    p = subprocess.run(cmd, capture_output=True, text=True)
    if p.returncode != 0:
        sys.exit(f"{' '.join(map(str, cmd))} failed:\n{p.stdout}{p.stderr}")
    m = re.search(r"run ([0-9.]+) ms", p.stderr)
    if not m:
        sys.exit(f"no timing from {cmd}:\n{p.stderr}")
    return p.stdout, float(m.group(1))


def best(cmd, runs):
    out, times = None, []
    for _ in range(runs):
        o, t = run(cmd)
        if out is not None and o != out:
            sys.exit(f"{cmd}: output changed between runs")
        out = o
        times.append(t)
    return out, min(times)


def main():
    args = sys.argv[1:]
    runs = 3
    if "--runs" in args:
        i = args.index("--runs")
        runs = int(args[i + 1])
        del args[i : i + 2]
    names = args or sorted(p.stem for p in (ROOT / "ts").glob("*.ts"))

    subprocess.run(["cargo", "build", "-q", "--release", "-p", "tsl-cli"], cwd=REPO, check=True)
    tsl = REPO / "target" / "release" / f"tsl{EXE}"
    bin_dir = pathlib.Path(tempfile.mkdtemp(prefix="tsl-bench-"))

    rows = []
    for name in names:
        go_bin = bin_dir / f"{name}{EXE}"
        subprocess.run(["go", "build", "-o", str(go_bin), str(ROOT / "go" / f"{name}.go")], check=True)
        ts = str(ROOT / "ts" / f"{name}.ts")
        out_jit, t_jit = best([tsl, "run", "--time", ts], runs)
        out_int, t_int = best([tsl, "run", "--no-jit", "--time", ts], runs)
        out_go, t_go = best([go_bin], runs)
        if not (out_jit == out_int == out_go):
            sys.exit(f"{name}: outputs differ\njit:\n{out_jit}\ninterpreter:\n{out_int}\ngo:\n{out_go}")
        rows.append((name, t_jit, t_int, t_go))
        print(f"{name}: jit {t_jit:.1f} ms, interpreter {t_int:.1f} ms, go {t_go:.1f} ms", file=sys.stderr)

    print("| benchmark | ts-lite JIT | ts-lite interpreter | Go | JIT / Go |")
    print("|---|---:|---:|---:|---:|")
    for name, t_jit, t_int, t_go in rows:
        print(f"| {name} | {t_jit:.0f} ms | {t_int:.0f} ms | {t_go:.0f} ms | {t_jit / t_go:.1f}x |")


if __name__ == "__main__":
    main()
