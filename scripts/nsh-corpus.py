#!/usr/bin/env python3
"""Type-checks nsh's app code with `tsl check` and summarizes the errors.

The corpus is the TS/TSX files of nsh's examples and website demos (design
doc 11.16); nsh's repository is only read. Every file is checked against the
declarations of one generated `.nsh` directory (gallery's by default).

usage: nsh-corpus.py [--nsh DIR] [--tsl EXE] [--types DIR] [--top N]
                     [--report FILE] [--filter TEXT]
"""

import argparse
import concurrent.futures
import collections
import os
import re
import subprocess
import sys

ERROR = re.compile(r"^error\[(\w+)\]: (.*)$")
LOCATION = re.compile(r"^\s*--> (.*):(\d+):(\d+)$")


def corpus(nsh):
    roots = [os.path.join(nsh, "examples"), os.path.join(nsh, "website", "demos")]
    skip = {".nsh", "node_modules", "target", "dist"}
    for root in roots:
        for dirpath, dirnames, filenames in os.walk(root):
            dirnames[:] = [d for d in dirnames if d not in skip]
            for f in sorted(filenames):
                if f.endswith((".ts", ".tsx")) and not f.endswith(".d.ts"):
                    yield os.path.join(dirpath, f)


def check(tsl, tsconfig, path):
    try:
        out = subprocess.run(
            [tsl, "check", "--tsconfig", tsconfig, path],
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
            timeout=300,
        )
        text = out.stdout + out.stderr
    except subprocess.TimeoutExpired:
        text = "error[TIMEOUT]: the check took over 300 s\n"
    errors = []
    lines = text.splitlines()
    for i, line in enumerate(lines):
        m = ERROR.match(line)
        if not m:
            continue
        loc = ""
        if i + 1 < len(lines):
            l = LOCATION.match(lines[i + 1])
            if l:
                loc = f"{l.group(1)}:{l.group(2)}"
        errors.append((m.group(1), m.group(2), loc))
    if out_failed(text) and not errors:
        errors.append(("CRASH", text.strip().splitlines()[-1] if text.strip() else "?", ""))
    return path, errors


def out_failed(text):
    return "panicked" in text or "thread '" in text


def normalize(msg):
    """The message with names and types replaced, to group similar errors."""
    return re.sub(r"`[^`]*`", "_", msg)


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    ap = argparse.ArgumentParser()
    ap.add_argument("--nsh", default="E:/work/nsh")
    ap.add_argument("--tsl", default=os.path.join(here, "..", "target", "release", "tsl.exe"))
    ap.add_argument("--types", default=None, help="the .nsh directory (gallery's by default)")
    ap.add_argument("--top", type=int, default=40)
    ap.add_argument("--report", default=None, help="write every error to this file")
    ap.add_argument("--filter", default=None, help="only files whose path contains this")
    args = ap.parse_args()
    types = args.types or os.path.join(args.nsh, "examples", "gallery", ".nsh")
    tsconfig = os.path.join(types, "tsconfig.json")
    files = [f for f in corpus(args.nsh) if not args.filter or args.filter in f]
    results = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=os.cpu_count() or 4) as pool:
        for r in pool.map(lambda f: check(args.tsl, tsconfig, f), files):
            results.append(r)
    clean = sum(1 for _, errs in results if not errs)
    print(f"{clean}/{len(results)} files check without errors")
    groups = collections.Counter()
    files_of = collections.defaultdict(set)
    sample = {}
    seen = set()
    for path, errs in results:
        for code, msg, loc in errs:
            key = (code, normalize(msg))
            files_of[key].add(path)
            # Errors in shared declarations repeat for every file: each
            # place counts once.
            if (code, msg, loc) in seen:
                continue
            seen.add((code, msg, loc))
            groups[key] += 1
            sample.setdefault(key, (msg, loc))
    print(f"{sum(groups.values())} distinct errors, {len(groups)} kinds\n")
    print(f"{'count':>6} {'files':>5}  code     message (sample location)")
    for (code, msg), n in groups.most_common(args.top):
        s_msg, s_loc = sample[(code, msg)]
        print(f"{n:>6} {len(files_of[(code, msg)]):>5}  {code:<8} {msg}  [{s_loc}]")
    if args.report:
        with open(args.report, "w", encoding="utf-8") as f:
            for path, errs in sorted(results):
                for code, msg, loc in errs:
                    f.write(f"{path}\t{code}\t{msg}\t{loc}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
