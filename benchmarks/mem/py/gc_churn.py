class Node:
    __slots__ = ("left", "right")

    def __init__(self, left, right):
        self.left = left
        self.right = right


def make_tree(depth):
    if depth == 0:
        return Node(None, None)
    return Node(make_tree(depth - 1), make_tree(depth - 1))


def count_nodes(n):
    l = n.left
    r = n.right
    if l is not None and r is not None:
        return 1 + count_nodes(l) + count_nodes(r)
    return 1


long_lived = make_tree(14)
total = 0
for _ in range(200):
    total += count_nodes(make_tree(13))
total += count_nodes(long_lived)
print(total)
