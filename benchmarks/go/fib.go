package main

import (
	"fmt"
	"os"
	"strconv"
	"time"
)

func fib(n float64) float64 {
	if n < 2 {
		return n
	}
	return fib(n-1) + fib(n-2)
}

func fibI32(n int32) int32 {
	if n < 2 {
		return n
	}
	return fibI32(n-1) + fibI32(n-2)
}

func main() {
	start := time.Now()
	fmt.Println(strconv.FormatFloat(fib(32), 'f', -1, 64))
	fmt.Println(fibI32(35))
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
