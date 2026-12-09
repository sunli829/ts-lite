package main

import (
	"fmt"
	"os"
	"strconv"
	"time"
)

type Shape interface {
	area() float64
}

type Rect struct{ w, h float64 }

func (r *Rect) area() float64 { return r.w * r.h }

type Circle struct{ r float64 }

func (c *Circle) area() float64 { return 3.0 * c.r * c.r }

func total(shapes []Shape, rounds int32) float64 {
	t := 0.0
	for k := int32(0); k < rounds; k++ {
		for _, s := range shapes {
			t += s.area()
		}
	}
	return t
}

func compose(f, g func(int32) int32) func(int32) int32 {
	return func(x int32) int32 { return g(f(x)) }
}

func closures(n int32) int32 {
	inc := func(x int32) int32 { return x + 1 }
	mask := func(x int32) int32 { return (x * 3) & 1023 }
	h := compose(inc, mask)
	acc := int32(0)
	for i := int32(0); i < n; i++ {
		acc = h(acc + i)
	}
	return acc
}

func main() {
	start := time.Now()
	shapes := []Shape{}
	for i := 0; i < 100; i++ {
		if i%2 == 0 {
			shapes = append(shapes, &Rect{float64(i), 2.0})
		} else {
			shapes = append(shapes, &Circle{float64(i)})
		}
	}
	fmt.Println(strconv.FormatFloat(total(shapes, 100000), 'f', -1, 64))
	fmt.Println(closures(10000000))
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
