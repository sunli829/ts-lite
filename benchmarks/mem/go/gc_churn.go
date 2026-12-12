package main

import "fmt"

type Node struct {
	left  *Node
	right *Node
}

func makeTree(depth int32) *Node {
	if depth == 0 {
		return &Node{}
	}
	return &Node{makeTree(depth - 1), makeTree(depth - 1)}
}

func countNodes(n *Node) int32 {
	if n.left != nil && n.right != nil {
		return 1 + countNodes(n.left) + countNodes(n.right)
	}
	return 1
}

func main() {
	longLived := makeTree(14)
	var total int64
	for round := 0; round < 200; round++ {
		total += int64(countNodes(makeTree(13)))
	}
	total += int64(countNodes(longLived))
	fmt.Printf("%d\n", total)
}
