import { performance } from "node:perf_hooks";

class TreeNode {
  constructor(left, right) {
    this.left = left;
    this.right = right;
  }
}

function bottomUp(depth) {
  if (depth === 0) {
    return new TreeNode(null, null);
  }
  return new TreeNode(bottomUp(depth - 1), bottomUp(depth - 1));
}

function check(t) {
  const l = t.left;
  const r = t.right;
  if (l !== null && r !== null) {
    return 1 + check(l) + check(r);
  }
  return 1;
}

const t0 = performance.now();
const maxDepth = 18;
console.log("stretch " + check(bottomUp(maxDepth + 1)));
const longLived = bottomUp(maxDepth);
for (let d = 4; d <= maxDepth; d += 2) {
  const iterations = 1 << (maxDepth - d + 4);
  let sum = 0;
  for (let i = 0; i < iterations; i++) {
    sum += check(bottomUp(d));
  }
  console.log(`${iterations} trees of depth ${d}: ${sum}`);
}
console.log("long lived " + check(longLived));
process.stderr.write(`run ${(performance.now() - t0).toFixed(2)} ms\n`);
