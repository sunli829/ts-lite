package main

import (
	"fmt"
	"os"
	"time"
)

func step1(x int32) <-chan int32 {
	ch := make(chan int32, 1)
	go func() {
		ch <- (x*3 + 1) & 0x3fffffff
	}()
	return ch
}

func step2(x int32) <-chan int32 {
	ch := make(chan int32, 1)
	go func() {
		a := <-step1(x)
		ch <- (a ^ (a >> 3)) & 0x3fffffff
	}()
	return ch
}

func step3(x int32) <-chan int32 {
	ch := make(chan int32, 1)
	go func() {
		b := <-step2(x)
		ch <- (b + (x & 15)) & 0x3fffffff
	}()
	return ch
}

func main() {
	start := time.Now()
	var acc int32
	for i := int32(0); i < 20000; i++ {
		acc = (acc + <-step3(i)) & 0x3fffffff
	}
	fmt.Println(acc)
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
