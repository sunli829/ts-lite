package main

import (
	"fmt"
	"math"
	"os"
	"strconv"
	"time"
)

func a(i, j int32) float64 {
	return 1.0 / float64((i+j)*(i+j+1)/2+i+1)
}

func mulAv(v, av []float64, n int32) {
	for i := int32(0); i < n; i++ {
		sum := 0.0
		for j := int32(0); j < n; j++ {
			sum += a(i, j) * v[j]
		}
		av[i] = sum
	}
}

func mulAtv(v, atv []float64, n int32) {
	for i := int32(0); i < n; i++ {
		sum := 0.0
		for j := int32(0); j < n; j++ {
			sum += a(j, i) * v[j]
		}
		atv[i] = sum
	}
}

func mulAtAv(v, out, tmp []float64, n int32) {
	mulAv(v, tmp, n)
	mulAtv(tmp, out, n)
}

func spectralNorm(n int32) float64 {
	u := []float64{}
	v := []float64{}
	tmp := []float64{}
	for i := int32(0); i < n; i++ {
		u = append(u, 1.0)
		v = append(v, 0.0)
		tmp = append(tmp, 0.0)
	}
	for i := 0; i < 10; i++ {
		mulAtAv(u, v, tmp, n)
		mulAtAv(v, u, tmp, n)
	}
	vBv, vv := 0.0, 0.0
	for i := int32(0); i < n; i++ {
		vBv += u[i] * v[i]
		vv += v[i] * v[i]
	}
	return math.Pow(vBv/vv, 0.5)
}

func main() {
	start := time.Now()
	// Shortest representation, like JavaScript's number formatting.
	fmt.Println(strconv.FormatFloat(spectralNorm(1000), 'f', -1, 64))
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
