package main

import (
	"fmt"
	"strconv"
)

func main() {
	const N = 200000
	m := make(map[string]int32)
	for i := int32(0); i < N; i++ {
		m["key_"+strconv.Itoa(int(i))+"_val"] = i
	}
	var sum int64
	for i := int32(0); i < N; i++ {
		if v, ok := m["key_"+strconv.Itoa(int(i))+"_val"]; ok {
			sum += int64(v)
		}
	}
	fmt.Printf("%d %d\n", len(m), sum)
}
