package main

import (
	"fmt"
	"os"
	"time"
)

type TreeNode struct {
	left, right *TreeNode
}

func bottomUp(depth int32) *TreeNode {
	if depth == 0 {
		return &TreeNode{}
	}
	return &TreeNode{bottomUp(depth - 1), bottomUp(depth - 1)}
}

func check(t *TreeNode) int32 {
	if t.left != nil && t.right != nil {
		return 1 + check(t.left) + check(t.right)
	}
	return 1
}

func main() {
	start := time.Now()
	maxDepth := int32(18)
	fmt.Printf("stretch %d\n", check(bottomUp(maxDepth+1)))
	longLived := bottomUp(maxDepth)
	for d := int32(4); d <= maxDepth; d += 2 {
		iterations := int32(1) << (maxDepth - d + 4)
		sum := int32(0)
		for i := int32(0); i < iterations; i++ {
			sum += check(bottomUp(d))
		}
		fmt.Printf("%d trees of depth %d: %d\n", iterations, d, sum)
	}
	fmt.Printf("long lived %d\n", check(longLived))
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
