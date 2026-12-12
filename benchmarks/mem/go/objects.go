package main

import "fmt"

type Record struct {
	id    int32
	flags int32
	x     float64
	y     float64
	next  *Record
}

func main() {
	const N = 500000
	items := make([]*Record, 0, N)
	var prev *Record
	for i := int32(0); i < N; i++ {
		r := &Record{
			id:    i,
			flags: i & 255,
			x:     float64(i) * 0.5,
			y:     float64(i) * 0.25,
			next:  prev,
		}
		items = append(items, r)
		prev = r
	}
	var sum int64
	for _, r := range items {
		sum += int64(r.id) + int64(r.flags) + int64(r.x) + int64(r.y)
	}
	fmt.Printf("%d %d\n", len(items), sum)
}
