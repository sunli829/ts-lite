// Allocation of many short-lived objects (garbage collector).
class TreeNode {
  constructor(
    public left: TreeNode | null,
    public right: TreeNode | null,
  ) {}
}

function bottomUp(depth: number): TreeNode {
  if (depth == 0) {
    return new TreeNode(null, null);
  }
  return new TreeNode(bottomUp(depth - 1), bottomUp(depth - 1));
}

function check(t: TreeNode): number {
  const l = t.left;
  const r = t.right;
  if (l !== null && r !== null) {
    return 1 + check(l) + check(r);
  }
  return 1;
}

const maxDepth: number = 18;
print("stretch " + check(bottomUp(maxDepth + 1)));
const longLived = bottomUp(maxDepth);
for (let d: number = 4; d <= maxDepth; d += 2) {
  const iterations: number = 1 << (maxDepth - d + 4);
  let sum: number = 0;
  for (let i: number = 0; i < iterations; i++) {
    sum += check(bottomUp(d));
  }
  print("" + iterations + " trees of depth " + d + ": " + sum);
}
print("long lived " + check(longLived));
