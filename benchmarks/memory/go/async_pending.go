package main

import "fmt"

func main() {
	const N = 50000
	inChans := make([]chan int32, N)
	outChans := make([]chan int32, N)
	for i := 0; i < N; i++ {
		inCh := make(chan int32, 1)
		outCh := make(chan int32, 1)
		inChans[i] = inCh
		outChans[i] = outCh
		add := int32(i & 7)
		go func(in <-chan int32, out chan<- int32, a int32) {
			v := <-in
			out <- v + a
		}(inCh, outCh, add)
	}
	for i := 0; i < N; i++ {
		inChans[i] <- int32(i)
	}
	var sum int64
	for i := 0; i < N; i++ {
		sum += int64(<-outChans[i])
	}
	fmt.Printf("%d %d\n", N, sum)
}
