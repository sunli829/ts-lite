package main

import (
	"fmt"
	"os"
	"time"
)

type Vec2 struct{ x, y float64 }

func add(a, b *Vec2) *Vec2 {
	return &Vec2{a.x + b.x, a.y + b.y}
}

func scale(v *Vec2, k float64) *Vec2 {
	return &Vec2{v.x * k, v.y * k}
}

func run(n int32) float64 {
	acc := 0.0
	for i := int32(0); i < n; i++ {
		f := float64(i & 255)
		a := &Vec2{f, f * 0.5}
		b := &Vec2{1.25, 2.5}
		c := scale(add(a, b), 0.5)
		acc += c.x + c.y
	}
	return acc
}

func main() {
	start := time.Now()
	fmt.Printf("%.2f\n", run(5000000))
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
