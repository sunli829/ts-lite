package main

import (
	"fmt"
	"os"
	"regexp"
	"strconv"
	"time"
)

func main() {
	start := time.Now()
	lines := make([]string, 1000)
	levels := []string{"INFO", "WARN", "ERROR"}
	for i := 0; i < 1000; i++ {
		if i%10 == 9 {
			lines[i] = "corrupt line #" + strconv.Itoa(i)
		} else {
			lvl := levels[i%3]
			lines[i] = fmt.Sprintf("[2026-12-12] %s user=u%d ms=%d", lvl, i%250, (i*17)%500)
		}
	}

	re := regexp.MustCompile(`^\[(\d{4}-\d{2}-\d{2})\]\s+(INFO|WARN|ERROR)\s+user=(\w+)\s+ms=(\d+)$`)
	var matched, errors, totalMs int32
	for round := 0; round < 50; round++ {
		for _, line := range lines {
			m := re.FindStringSubmatch(line)
			if m != nil {
				matched++
				if m[2] == "ERROR" {
					errors++
				}
				v, _ := strconv.Atoi(m[4])
				totalMs += int32(v)
			}
		}
	}
	fmt.Printf("%d %d %d\n", matched, errors, totalMs)
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
