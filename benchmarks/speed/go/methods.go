package main

import (
	"fmt"
	"os"
	"strconv"
	"time"
)

type Vec2 struct{ x, y float64 }

func (v *Vec2) GetX() float64 { return v.x }
func (v *Vec2) GetY() float64 { return v.y }
func (v *Vec2) Dot(o *Vec2) float64 {
	return v.GetX()*o.GetX() + v.GetY()*o.GetY()
}
func (v *Vec2) Scaled(k float64) float64 { return v.GetX()*k + v.GetY() }

type Tagged struct {
	Vec2
	tag int32
}

func run(n int32) float64 {
	a := &Vec2{1.5, 2.0}
	b := &Tagged{Vec2{0.5, 4.0}, 7}
	t := 0.0
	for i := int32(0); i < n; i++ {
		t += a.Dot(&b.Vec2) + b.Scaled(0.25)
	}
	return t
}

func main() {
	start := time.Now()
	fmt.Println(strconv.FormatFloat(run(50000000), 'f', -1, 64))
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
