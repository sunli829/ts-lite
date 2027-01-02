#!/usr/bin/env python3
"""Compares built-ins, one operation per case, with QuickJS.

Usage:
    python benchmarks/builtins.py --qjs PATH [name ...] [--bin PATH ...] [--jit] [--instructions]

The cases are in `benchmarks/builtins.txt`. Without native code, as on iOS, a
loop in the prelude costs many times what a loop in the runtime does: this
finds the built-ins where that shows. It is not part of CI.

`--bin`: builds of the example `run` to compare (default: that of this
checkout; `cargo build --release --features "vm std-all" --example run`).
`--jit`: with native code. `--instructions`: instructions retired of the whole
process, in millions, in place of ms of the timed part (macOS only). They vary
less, and say whether a change makes a case slower.

QuickJS runs the JavaScript `bun build` makes of a case. The cases are sorted
by the last build's time over that of QuickJS.
"""

import argparse
import pathlib
import re
import statistics
import subprocess
import tempfile

HERE = pathlib.Path(__file__).resolve().parent


def cases():
    text = (HERE / "builtins.txt").read_text()
    for case in re.split(r"^== ", text, flags=re.M)[1:]:
        name, rest = case.split("\n", 1)
        setup, _, body = rest.rpartition("--\n")
        yield name, (
            f"{setup}function body(): number {{ let s = 0; {body} return s; }}\n"
            "body(); let best = 1e9; let result = 0;\n"
            "for (let k = 0; k < 4; k++) {\n"
            "  const t = performance.now(); result = body();\n"
            "  best = Math.min(best, performance.now() - t);\n"
            "}\n"
            'console.log("T", best, result);\n'
        )


def run(cmd, instructions):
    runs = []
    for _ in range(3 if instructions else 1):
        timed = ["/usr/bin/time", "-l"] if instructions else []
        p = subprocess.run([*timed, *cmd], capture_output=True, text=True, timeout=300)
        m = re.search(r"^T (\S+) (.*)", p.stdout, re.M)
        if not m:
            return None, " ".join((p.stderr or p.stdout).split())[:150]
        n = float(m[1])
        if instructions:
            n = int(re.search(r"(\d+)\s+instructions retired", p.stderr)[1]) / 1e6
        runs.append(n)
    return statistics.median(runs), m[2]


def main():
    args = argparse.ArgumentParser(usage=__doc__)
    args.add_argument("names", nargs="*")
    args.add_argument("--qjs", required=True)
    args.add_argument("--bin", action="append")
    args.add_argument("--jit", action="store_true")
    args.add_argument("--instructions", action="store_true")
    args = args.parse_args()
    bins = args.bin or [str(HERE.parent / "target/release/examples/run")]
    options = [] if args.jit else ["--no-jit"]
    rows = []
    with tempfile.TemporaryDirectory() as tmp:
        for name, program in cases():
            if args.names and name not in args.names:
                continue
            ts, js = pathlib.Path(tmp, "case.ts"), pathlib.Path(tmp, "case.js")
            ts.write_text(program)
            subprocess.run(["bun", "build", "--no-bundle", ts, "--outfile", js], check=True, capture_output=True)
            quickjs = run([args.qjs, js], args.instructions)
            rows.append((name, quickjs, [run([b, *options, ts], args.instructions) for b in bins]))
    ratio = lambda row: (row[2][-1][0] or 0) / (row[1][0] or 1)
    print(f"{'case':12} {'QuickJS':>9} " + " ".join(f"{pathlib.Path(b).name[-9:]:>9}" for b in bins) + "   ratio")
    for row in sorted(rows, key=ratio, reverse=True):
        name, quickjs, ours = row
        times = " ".join(f"{t or 0:9.2f}" for t, _ in [quickjs, *ours])
        errors = [f"  {r}" for t, r in [quickjs, *ours] if t is None]
        if not errors and any(r != quickjs[1] for _, r in ours):
            errors = ["  another result"]
        print(f"{name:12} {times}  {ratio(row):6.2f}{''.join(errors)}")


if __name__ == "__main__":
    main()
