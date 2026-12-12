#!/usr/bin/env python3
"""Measures Peak RSS memory usage across ts-lite (JIT, interp, compressed-ptrs),
Node.js, Go, and Python.

Usage:
    python benchmarks/run_mem.py [name ...] [--runs N] [--targets list] [--no-build]

Targets (comma-separated, default: jit,interp,node,go,python):
    jit, interp, cptr, node, go, python

Each benchmark lives in:
    benchmarks/memory/ts/<name>.ts
    benchmarks/memory/node/<name>.mjs
    benchmarks/memory/go/<name>.go
    benchmarks/memory/py/<name>.py

Peak RSS (PeakWorkingSetSize on Windows, ru_maxrss on Unix) is read directly
from the OS kernel for each child process; the median of N runs is reported,
and stdout of every enabled runtime must match byte-for-byte.
"""

import ctypes
import math
import os
import pathlib
import shutil
import statistics
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent / "memory"
REPO = ROOT.parent.parent
EXE = ".exe" if sys.platform == "win32" else ""
ALL_TARGETS = ["jit", "interp", "cptr", "node", "go", "python"]


if sys.platform == "win32":
    class PROCESS_MEMORY_COUNTERS(ctypes.Structure):
        _fields_ = [
            ("cb", ctypes.c_uint32),
            ("PageFaultCount", ctypes.c_uint32),
            ("PeakWorkingSetSize", ctypes.c_size_t),
            ("WorkingSetSize", ctypes.c_size_t),
            ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPagedPoolUsage", ctypes.c_size_t),
            ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
            ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
            ("PagefileUsage", ctypes.c_size_t),
            ("PeakPagefileUsage", ctypes.c_size_t),
        ]

    _kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    _K32GetProcessMemoryInfo = _kernel32.K32GetProcessMemoryInfo
    _K32GetProcessMemoryInfo.argtypes = [
        ctypes.c_void_p,
        ctypes.POINTER(PROCESS_MEMORY_COUNTERS),
        ctypes.c_uint32,
    ]
    _K32GetProcessMemoryInfo.restype = ctypes.c_int

    def run_peak_rss_bytes(cmd):
        p = subprocess.Popen(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        out, err = p.communicate()
        if p.returncode != 0:
            sys.exit(f"{' '.join(map(str, cmd))} failed (exit {p.returncode}):\n{out}{err}")
        pmc = PROCESS_MEMORY_COUNTERS()
        pmc.cb = ctypes.sizeof(pmc)
        ok = _K32GetProcessMemoryInfo(int(p._handle), ctypes.byref(pmc), pmc.cb)
        if not ok:
            sys.exit(f"K32GetProcessMemoryInfo failed: {ctypes.get_last_error()}")
        return out, int(pmc.PeakWorkingSetSize)
else:
    def run_peak_rss_bytes(cmd):
        p = subprocess.Popen(
            cmd,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        out = p.stdout.read()
        err = p.stderr.read()
        p.stdout.close()
        p.stderr.close()
        _, status, rusage = os.wait4(p.pid, 0)
        p.returncode = os.waitstatus_to_exitcode(status)
        if p.returncode != 0:
            sys.exit(f"{' '.join(map(str, cmd))} failed (exit {p.returncode}):\n{out}{err}")
        # macOS reports ru_maxrss in bytes, Linux in KiB.
        mult = 1 if sys.platform == "darwin" else 1024
        return out, int(rusage.ru_maxrss) * mult


def measure(cmd, runs):
    out = None
    samples = []
    for _ in range(runs):
        o, rss = run_peak_rss_bytes(cmd)
        if out is not None and o != out:
            sys.exit(f"{cmd}: output changed between runs")
        out = o
        samples.append(rss / (1024.0 * 1024.0))
    return out, statistics.median(samples)


def fmt_mb(mb):
    if mb is None:
        return "-"
    if mb < 10.0:
        return f"{mb:.2f} MB"
    if mb < 100.0:
        return f"{mb:.1f} MB"
    return f"{mb:.0f} MB"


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
    explicit_targets = None
    no_build = False

    if "--no-build" in args:
        args.remove("--no-build")
        no_build = True
    if "--runs" in args:
        i = args.index("--runs")
        runs = int(args[i + 1])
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

    tsl_cptr = REPO / "target" / "release-cptr" / f"tsl{EXE}"
    if "cptr" in targets and not no_build:
        subprocess.run(
            [
                "cargo",
                "build",
                "-q",
                "--release",
                "-p",
                "tsl-cli",
                "--features",
                "compressed-ptrs",
                "--target-dir",
                str(REPO / "target" / "cptr"),
            ],
            cwd=REPO,
            check=True,
        )
    if "cptr" in targets:
        tsl_cptr = REPO / "target" / "cptr" / "release" / f"tsl{EXE}"

    bin_dir = pathlib.Path(tempfile.mkdtemp(prefix="tsl-mem-bench-"))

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
        mems = {}
        outputs = {}

        ts_path = str(ROOT / "ts" / f"{name}.ts")
        if "jit" in targets:
            outputs["jit"], mems["jit"] = measure([str(tsl), "run", ts_path], runs)
        if "interp" in targets:
            outputs["interp"], mems["interp"] = measure(
                [str(tsl), "run", "--no-jit", ts_path], runs
            )
        if "cptr" in targets:
            outputs["cptr"], mems["cptr"] = measure([str(tsl_cptr), "run", ts_path], runs)
        if "node" in targets:
            node_path = str(ROOT / "node" / f"{name}.mjs")
            outputs["node"], mems["node"] = measure([node_bin, node_path], runs)
        if "go" in targets:
            go_exe = bin_dir / f"{name}{EXE}"
            subprocess.run(
                [go_bin_tool, "build", "-o", str(go_exe), str(ROOT / "go" / f"{name}.go")],
                check=True,
            )
            outputs["go"], mems["go"] = measure([str(go_exe)], runs)
        if "python" in targets:
            py_path = str(ROOT / "py" / f"{name}.py")
            outputs["python"], mems["python"] = measure([py_bin, py_path], runs)

        ref_target = next(iter(outputs))
        ref_out = outputs[ref_target]
        for target, out in outputs.items():
            if out != ref_out:
                sys.exit(
                    f"{name}: outputs differ between `{ref_target}` and `{target}`\n"
                    f"--- {ref_target} ---\n{ref_out}--- {target} ---\n{out}"
                )

        rows.append((name, mems))
        summary = ", ".join(f"{t} {fmt_mb(mems[t])}" for t in targets)
        print(f"{name}: {summary}", file=sys.stderr)

    labels = {
        "jit": "ts-lite JIT",
        "interp": "ts-lite interp",
        "cptr": "ts-lite cptr",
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
        ratios.append(("JIT / Python", "jit", "python"))

    header = ["benchmark"] + cols + [r[0] for r in ratios]
    print("| " + " | ".join(header) + " |")
    print("|---" + "|---:" * (len(header) - 1) + "|")
    for name, mems in rows:
        vals = [fmt_mb(mems.get(t)) for t in targets]
        rvals = [fmt_ratio(mems.get(a), mems.get(b)) for _, a, b in ratios]
        print("| " + " | ".join([name] + vals + rvals) + " |")

    if len(rows) > 1 and ratios:
        geomeans = []
        for _, a, b in ratios:
            rs = [
                mems[a] / mems[b]
                for _, mems in rows
                if mems.get(a) and mems.get(b) and mems[b] > 0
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
