// Regular expression matching and capture extraction over synthetic log lines.
const lines: string[] = [];
const levels: string[] = ["INFO", "WARN", "ERROR"];
for (let i: number = 0; i < 1000; i++) {
  if (i % 10 == 9) {
    lines.push("corrupt line #" + i);
  } else {
    const lvl = levels[i % 3];
    lines.push(`[2026-12-12] ${lvl} user=u${i % 250} ms=${(i * 17) % 500}`);
  }
}

const re = /^\[(\d{4}-\d{2}-\d{2})\]\s+(INFO|WARN|ERROR)\s+user=(\w+)\s+ms=(\d+)$/;
let matched: number = 0;
let errors: number = 0;
let totalMs: number = 0;

for (let round: number = 0; round < 50; round++) {
  for (let i: number = 0; i < lines.length; i++) {
    const m = re.exec(lines[i]);
    if (m !== null) {
      matched++;
      if (m[2] == "ERROR") {
        errors++;
      }
      totalMs += (parseInt(m[4], 10));
    }
  }
}

print(`${matched} ${errors} ${totalMs}`);
