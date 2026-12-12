import { performance } from "node:perf_hooks";

const t0 = performance.now();
const lines = [];
const levels = ["INFO", "WARN", "ERROR"];
for (let i = 0; i < 1000; i++) {
  if (i % 10 === 9) {
    lines.push("corrupt line #" + i);
  } else {
    const lvl = levels[i % 3];
    lines.push(`[2026-12-12] ${lvl} user=u${i % 250} ms=${(i * 17) % 500}`);
  }
}

const re = /^\[(\d{4}-\d{2}-\d{2})\]\s+(INFO|WARN|ERROR)\s+user=(\w+)\s+ms=(\d+)$/;
let matched = 0;
let errors = 0;
let totalMs = 0;

for (let round = 0; round < 50; round++) {
  for (let i = 0; i < lines.length; i++) {
    const m = re.exec(lines[i]);
    if (m !== null) {
      matched++;
      if (m[2] === "ERROR") {
        errors++;
      }
      totalMs = (totalMs + parseInt(m[4], 10)) | 0;
    }
  }
}

console.log(`${matched} ${errors} ${totalMs}`);
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
