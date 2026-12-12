package main

import (
	"fmt"
	"os"
	"time"
)

func mandelbrot(size int32) int32 {
	count := int32(0)
	for y := int32(0); y < size; y++ {
		ci := 2.0*float64(y)/float64(size) - 1.0
		for x := int32(0); x < size; x++ {
			cr := 2.0*float64(x)/float64(size) - 1.5
			zr, zi := 0.0, 0.0
			i := int32(0)
			for i < 50 && zr*zr+zi*zi <= 4.0 {
				t := zr*zr - zi*zi + cr
				zi = 2.0*zr*zi + ci
				zr = t
				i++
			}
			if i == 50 {
				count++
			}
		}
	}
	return count
}

func main() {
	start := time.Now()
	fmt.Println(mandelbrot(1600))
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
