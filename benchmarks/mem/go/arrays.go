package main

import "fmt"

func main() {
	ints := make([]int32, 4000000)
	for i := range ints {
		ints[i] = int32(i & 1023)
	}
	floats := make([]float64, 2000000)
	for i := range floats {
		floats[i] = float64(i&255) * 0.5
	}
	bytes := make([]uint8, 8000000)
	for i := range bytes {
		bytes[i] = uint8(i & 255)
	}
	var sum int64
	for _, v := range ints {
		sum += int64(v)
	}
	for _, v := range floats {
		sum += int64(v)
	}
	for _, v := range bytes {
		sum += int64(v)
	}
	fmt.Printf("%d\n", sum)
}
