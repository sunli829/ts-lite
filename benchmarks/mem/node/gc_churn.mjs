class Node {
  constructor(left, right) {
    this.left = left;
    this.right = right;
  }
}

function makeTree(depth) {
  if (depth === 0) return new Node(null, null);
  return new Node(makeTree(depth - 1), makeTree(depth - 1));
}

function countNodes(n) {
  const l = n.left;
  const r = n.right;
  if (l !== null && r !== null) {
    return 1 + countNodes(l) + countNodes(r);
  }
  return 1;
}

const longLived = makeTree(14);
let total = 0;
for (let round = 0; round < 200; round++) {
  total += countNodes(makeTree(13));
}
total += countNodes(longLived);
console.log(`${total}`);
