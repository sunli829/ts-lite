// Heavy short-lived object churn with one long-lived structure (measures GC peak RSS containment).
class Node {
  constructor(
    public left: Node | null,
    public right: Node | null,
  ) {}
}

function makeTree(depth: number): Node {
  if (depth == 0) {
    return new Node(null, null);
  }
  return new Node(makeTree(depth - 1), makeTree(depth - 1));
}

function countNodes(n: Node): number {
  const l = n.left;
  const r = n.right;
  if (l !== null && r !== null) {
    return 1 + countNodes(l) + countNodes(r);
  }
  return 1;
}

const longLived = makeTree(14);
let total: number = 0;
for (let round: number = 0; round < 200; round++) {
  total += (countNodes(makeTree(13)));
}
total += (countNodes(longLived));
print(`${total}`);
