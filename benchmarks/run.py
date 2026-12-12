#!/usr/bin/env python3
"""Runs the benchmarks across ts-lite (JIT and interpreter), Node.js, Go, and Python.

Usage:
    python benchmarks/run.py [name ...] [--runs N] [--py-runs M] [--targets list] [--no-build]

Targets (comma-separated, default: all available):
    jit, interp, node, go, python

Each benchmark lives in:
    benchmarks/speed/ts/<name>.ts
    benchmarks/speed/node/<name>.mjs
    benchmarks/speed/go/<name>.go
    benchmarks/speed/py/<name>.py

Times are measured inside each program (`run X.XX ms` on stderr), so process
startup is excluded; the best of N runs is reported, and stdout of every
enabled runtime must match byte-for-byte.
"""

import math
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent / "speed"
REPO = ROOT.parent.parent
EXE = ".exe" if sys.platform == "win32" else ""
ALL_TARGETS = ["jit", "interp", "node", "go", "python"]


def run(cmd):
    p = subprocess.run(cmd, capture_output=True, text=True)
    if p.returncode != 0:
        sys.exit(f"{' '.join(map(str, cmd))} failed:\n{p.stdout}{p.stderr}")
    m = re.search(r"run ([0-9.]+) ms", p.stderr)
    if not m:
        sys.exit(f"no timing from {cmd}:\n{p.stderr}")
    return p.stdout, float(m.group(1))


def best(cmd, runs, slow_cap_ms=None):
    out, times = None, []
    for i in range(runs):
        o, t = run(cmd)
        if out is not None and o != out:
            sys.exit(f"{cmd}: output changed between runs")
        out = o
        times.append(t)
        if i == 0 and slow_cap_ms is not None and t >= slow_cap_ms:
            break
    return out, min(times)


def fmt_ms(t):
    if t is None:
        return "-"
    if t < 10.0:
        return f"{t:.2f} ms"
    if t < 100.0:
        return f"{t:.1f} ms"
    return f"{t:.0f} ms"


def fmt_ratio(a, b):
    if a is None or b is None or b <= 0.0:
        return "-"
    return f"{a / b:.2f}x"


def tool_version(cmd):
    try:
        p = subprocess.run(cmd, capture_output=True, text=True)
        if p.returncode == 0:
            return (p.stdout or p.stderr).strip().splitlines()[0]
    except OSError:
        pass
    return None


def main():
    args = sys.argv[1:]
    runs = 3
    py_runs = None
    explicit_targets = None
    no_build = False

    if "--no-build" in args:
        args.remove("--no-build")
        no_build = True
    if "--runs" in args:
        i = args.index("--runs")
        runs = int(args[i + 1])
        del args[i : i + 2]
    if "--py-runs" in args:
        i = args.index("--py-runs")
        py_runs = int(args[i + 1])
        del args[i : i + 2]
    if "--targets" in args:
        i = args.index("--targets")
        explicit_targets = [t.strip() for t in args[i + 1].split(",") if t.strip()]
        del args[i : i + 2]

    names = args or sorted(p.stem for p in (ROOT / "ts").glob("*.ts"))

    node_bin = shutil.which("node")
    go_bin_tool = shutil.which("go")
    py_bin = sys.executable

    if explicit_targets is not None:
        for t in explicit_targets:
            if t not in ALL_TARGETS:
                sys.exit(f"unknown target `{t}` (expected one of {', '.join(ALL_TARGETS)})")
        targets = explicit_targets
    else:
        targets = ["jit", "interp"]
        if node_bin:
            targets.append("node")
        if go_bin_tool:
            targets.append("go")
        if py_bin:
            targets.append("python")

    if "node" in targets and not node_bin:
        sys.exit("`node` not found on PATH")
    if "go" in targets and not go_bin_tool:
        sys.exit("`go` not found on PATH")

    if ("jit" in targets or "interp" in targets) and not no_build:
        subprocess.run(
            ["cargo", "build", "-q", "--release", "-p", "tsl-cli"],
            cwd=REPO,
            check=True,
        )
    tsl = REPO / "target" / "release" / f"tsl{EXE}"
    bin_dir = pathlib.Path(tempfile.mkdtemp(prefix="tsl-bench-"))

    versions = []
    if "node" in targets:
        v = tool_version([node_bin, "--version"])
        if v:
            versions.append(f"Node.js {v}")
    if "go" in targets:
        v = tool_version([go_bin_tool, "version"])
        if v:
            versions.append(v)
    if "python" in targets:
        v = tool_version([py_bin, "--version"])
        if v:
            versions.append(v)
    if versions:
        print("Runtimes: " + " | ".join(versions), file=sys.stderr)

    rows = []
    for name in names:
        times = {}
        outputs = {}

        ts_path = str(ROOT / "ts" / f"{name}.ts")
        if "jit" in targets:
            outputs["jit"], times["jit"] = best([tsl, "run", "--time", ts_path], runs)
        if "interp" in targets:
            outputs["interp"], times["interp"] = best(
                [tsl, "run", "--no-jit", "--time", ts_path], runs, slow_cap_ms=2000.0
            )
        if "node" in targets:
            node_path = str(ROOT / "node" / f"{name}.mjs")
            outputs["node"], times["node"] = best([node_bin, node_path], runs)
        if "go" in targets:
            go_exe = bin_dir / f"{name}{EXE}"
            subprocess.run(
                [go_bin_tool, "build", "-o", str(go_exe), str(ROOT / "go" / f"{name}.go")],
                check=True,
            )
            outputs["go"], times["go"] = best([str(go_exe)], runs)
        if "python" in targets:
            py_path = str(ROOT / "py" / f"{name}.py")
            pr = py_runs if py_runs is not None else runs
            outputs["python"], times["python"] = best(
                [py_bin, py_path], pr, slow_cap_ms=1000.0
            )

        ref_target = next(iter(outputs))
        ref_out = outputs[ref_target]
        for target, out in outputs.items():
            if out != ref_out:
                sys.exit(
                    f"{name}: outputs differ between `{ref_target}` and `{target}`\n"
                    f"--- {ref_target} ---\n{ref_out}--- {target} ---\n{out}"
                )

        rows.append((name, times))
        summary = ", ".join(f"{t} {fmt_ms(times[t])}" for t in targets)
        print(f"{name}: {summary}", file=sys.stderr)

    # Print Markdown comparison table
    labels = {
        "jit": "ts-lite JIT",
        "interp": "ts-lite interp",
        "node": "Node.js",
        "go": "Go",
        "python": "Python",
    }
    cols = [labels[t] for t in targets]
    ratios = []
    if "jit" in targets and "node" in targets:
        ratios.append(("JIT / Node", "jit", "node"))
    if "jit" in targets and "go" in targets:
        ratios.append(("JIT / Go", "jit", "go"))
    if "jit" in targets and "python" in targets:
        ratios.append(("Python / JIT", "python", "jit"))

    header = ["benchmark"] + cols + [r[0] for r in ratios]
    print("| " + " | ".join(header) + " |")
    print("|---" + "|---:" * (len(header) - 1) + "|")
    for name, times in rows:
        vals = [fmt_ms(times.get(t)) for t in targets]
        rvals = [fmt_ratio(times.get(a), times.get(b)) for _, a, b in ratios]
        print("| " + " | ".join([name] + vals + rvals) + " |")

    if len(rows) > 1 and ratios:
        geomeans = []
        for _, a, b in ratios:
            rs = [
                times[a] / times[b]
                for _, times in rows
                if times.get(a) and times.get(b) and times[b] > 0
            ]
            if rs:
                gm = math.exp(sum(math.log(x) for x in rs) / len(rs))
                geomeans.append(f"{gm:.2f}x")
            else:
                geomeans.append("-")
        print(
            "| **geomean** | "
            + " | ".join(["-"] * len(targets) + geomeans)
            + " |"
        )


if __name__ == "__main__":
    main()
