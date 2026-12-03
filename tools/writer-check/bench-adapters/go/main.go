// writerbench <xlsx-excelize|csv-go|version> <rows> <out>: the benchmark workloads with Go libraries.
package main

import (
	"bufio"
	"encoding/csv"
	"fmt"
	"os"
	"runtime/debug"
	"strconv"
	"time"

	"github.com/xuri/excelize/v2"
)

func name(i int) string   { return fmt.Sprintf("Customer %d", i) }
func arabic(i int) string { return fmt.Sprintf("العميل رقم %d في الرياض", i) }
func amount(i int) float64 { return float64(i%10000) * 1.25 }

var head = []string{"id", "name", "الاسم", "amount", "date", "paid"}

func must(err error) {
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

func xlsx(rows int, out string) {
	f := excelize.NewFile()
	rtl := true
	must(f.SetSheetView("Sheet1", 0, &excelize.ViewOptions{RightToLeft: &rtl}))
	money, err := f.NewStyle(&excelize.Style{CustomNumFmt: strPtr("#,##0.00")})
	must(err)
	date, err := f.NewStyle(&excelize.Style{CustomNumFmt: strPtr("dd/mm/yyyy")})
	must(err)
	sw, err := f.NewStreamWriter("Sheet1")
	must(err)
	h := make([]interface{}, len(head))
	for i, s := range head {
		h[i] = s
	}
	must(sw.SetRow("A1", h))
	for i := 0; i < rows; i++ {
		d := time.Date(2026, time.Month(i%12+1), i%28+1, 0, 0, 0, 0, time.UTC)
		must(sw.SetRow("A"+strconv.Itoa(i+2), []interface{}{
			i, name(i), arabic(i),
			excelize.Cell{StyleID: money, Value: amount(i)},
			excelize.Cell{StyleID: date, Value: d},
			i%2 == 0,
		}))
	}
	must(sw.Flush())
	must(f.SaveAs(out))
}

func strPtr(s string) *string { return &s }

func csvOut(rows int, out string) {
	fh, err := os.Create(out)
	must(err)
	bw := bufio.NewWriterSize(fh, 1<<20)
	bw.WriteString("\xEF\xBB\xBF")
	w := csv.NewWriter(bw)
	must(w.Write(head))
	for i := 0; i < rows; i++ {
		must(w.Write([]string{strconv.Itoa(i), name(i), arabic(i), fmt.Sprintf("%.2f", amount(i)),
			fmt.Sprintf("2026-%02d-%02d", i%12+1, i%28+1), strconv.FormatBool(i%2 == 0)}))
	}
	w.Flush()
	must(w.Error())
	must(bw.Flush())
	must(fh.Close())
}

func main() {
	if len(os.Args) == 2 && os.Args[1] == "version" {
		bi, _ := debug.ReadBuildInfo()
		for _, d := range bi.Deps {
			if d.Path == "github.com/xuri/excelize/v2" {
				fmt.Printf("{\"excelize\":%q,\"go\":%q}\n", d.Version, bi.GoVersion)
			}
		}
		return
	}
	rows, err := strconv.Atoi(os.Args[2])
	must(err)
	switch os.Args[1] {
	case "xlsx-excelize":
		xlsx(rows, os.Args[3])
	case "csv-go":
		csvOut(rows, os.Args[3])
	default:
		fmt.Fprintln(os.Stderr, "unknown writer")
		os.Exit(2)
	}
}
