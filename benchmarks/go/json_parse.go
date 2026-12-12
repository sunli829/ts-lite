package main

import (
	"encoding/json"
	"fmt"
	"os"
	"strings"
	"time"
)

type LineItem struct {
	Sku   string  `json:"sku"`
	Qty   int32   `json:"qty"`
	Price float64 `json:"price"`
}

type Order struct {
	Id       int32      `json:"id"`
	Customer string     `json:"customer"`
	Active   bool       `json:"active"`
	Items    []LineItem `json:"items"`
}

func buildJson(count int) []byte {
	parts := make([]string, 0, count)
	for i := 0; i < count; i++ {
		active := "false"
		if i%2 == 0 {
			active = "true"
		}
		parts = append(parts, fmt.Sprintf(
			`{"id":%d,"customer":"user_%d","active":%s,"items":[{"sku":"A-%d","qty":%d,"price":%.1f},{"sku":"B-%d","qty":%d,"price":%.2f}]}`,
			i, i, active, i, (i%5)+1, float64(i%100)+0.5, i, (i%3)+1, float64(i%50)+0.25,
		))
	}
	return []byte("[" + strings.Join(parts, ",") + "]")
}

func main() {
	start := time.Now()
	payload := buildJson(500)
	var sumIds int32
	var sumQty int32
	var sumPrice float64
	for r := 0; r < 40; r++ {
		var orders []Order
		if err := json.Unmarshal(payload, &orders); err != nil {
			panic(err)
		}
		for i := range orders {
			o := &orders[i]
			sumIds += o.Id
			if o.Active {
				for j := range o.Items {
					it := &o.Items[j]
					sumQty += it.Qty
					sumPrice += it.Price * float64(it.Qty)
				}
			}
		}
	}
	fmt.Printf("%d %d %.2f\n", sumIds, sumQty, sumPrice)
	fmt.Fprintf(os.Stderr, "run %.2f ms\n", float64(time.Since(start).Microseconds())/1000)
}
