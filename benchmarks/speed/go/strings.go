package main

import (
	"fmt"
	"os"
	"strconv"
	"time"
)

func build(n int32) int32 {
	total := int32(0)
	for i := int32(0); i < n; i++ {
		s := "item-" + strconv.Itoa(int(i)) + "-" + strconv.Itoa(int(i*7))
		total += int32(len(s))
	}
	return total
}

func compare(n int32) int32 {
	words := []string{}
	for i := 0; i < 1000; i++ {
		words = append(words, "w"+strconv.Itoa((i*7919)%1000))
	}
	less := int32(0)
	for k := int32(0); k < n; k++ {
		for i := 1; i < 1000; i++ {
			if words[i-1] < words[i] {
				less++
			}
		}
	}
	return less
}

func main() {
	start := time.Now()
	fmt.Println(build(1000000))
	fmt.Println(compare(2000))
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
