package main

import (
	"fmt"
	"os"
	"strconv"
	"time"
)

func main() {
	start := time.Now()
	const n int32 = 50000
	keys := make([]string, n)
	for i := int32(0); i < n; i++ {
		keys[i] = "key_" + strconv.Itoa(int(i))
	}

	m := make(map[string]int32, n)
	for i := int32(0); i < n; i++ {
		m[keys[i]] = i * 3
	}

	var sum int32
	for round := int32(0); round < 4; round++ {
		for i := int32(0); i < n; i++ {
			k := keys[i]
			if v, ok := m[k]; ok {
				next := (v + round + 1) & 0x3fffffff
				m[k] = next
				sum = (sum + next) & 0x3fffffff
			}
		}
	}

	for i := int32(0); i < n; i += 3 {
		delete(m, keys[i])
	}

	var remaining int32
	for i := int32(0); i < n; i++ {
		if _, ok := m[keys[i]]; ok {
			remaining++
		}
	}
	fmt.Printf("%d %d %d\n", len(m), remaining, sum)
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
