// xlsxcase <case.json> <out.xlsx>: writes an xlsx case with excelize (public API only). Exit 3: not supported.
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"regexp"
	"strconv"
	"strings"
	"time"

	"github.com/xuri/excelize/v2"
)

type unsupported string

func no(format string, a ...any) { panic(unsupported(fmt.Sprintf(format, a...))) }
func must(err error) {
	if err != nil {
		panic(err)
	}
}

type M = map[string]any

func get(m M, k string) any { return m[k] }
func str(v any) string      { s, _ := v.(string); return s }
func num(v any) float64     { f, _ := v.(float64); return f }
func arr(v any) []any       { a, _ := v.([]any); return a }
func obj(v any) M           { m, _ := v.(M); return m }

var borderStyle = map[string]int{"thin": 1, "medium": 2, "dashed": 3, "dotted": 4, "thick": 5, "double": 6, "hair": 7}
var ops = map[string]string{"=": "==", ">": ">", "<": "<", ">=": ">=", "<=": "<=", "<>": "!=", "!=": "!="}
var cellRe = regexp.MustCompile(`^([A-Z]+)(\d+)$`)

func a1(ref string) (int, int) {
	m := cellRe.FindStringSubmatch(ref)
	c, r, err := excelize.CellNameToCoordinates(m[1] + m[2])
	must(err)
	return r, c
}

func main() {
	defer func() {
		if r := recover(); r != nil {
			if u, ok := r.(unsupported); ok {
				fmt.Fprintln(os.Stderr, string(u))
				os.Exit(3)
			}
			fmt.Fprintln(os.Stderr, r)
			os.Exit(1)
		}
	}()
	raw, err := os.ReadFile(os.Args[1])
	must(err)
	var kase M
	must(json.Unmarshal(raw, &kase))
	f := excelize.NewFile()
	styles := map[string]int{}
	styleFor := func(cell M) int {
		st := M{}
		if s := obj(cell["style"]); s != nil {
			st = s
		}
		font, _ := json.Marshal(st["font"])
		key := fmt.Sprint(string(font), st["fill"], st["border"], st["align"], cell["fmt"], cell["bold"], strings.Contains(str(cell["v"]), "\n"))
		if id, ok := styles[key]; ok {
			return id
		}
		s := &excelize.Style{}
		used := false
		fo := obj(st["font"])
		if fo != nil || cell["bold"] == true {
			s.Font = &excelize.Font{}
			used = true
			if fo["bold"] == true || cell["bold"] == true {
				s.Font.Bold = true
			}
			if fo["italic"] == true {
				s.Font.Italic = true
			}
			if u := str(fo["underline"]); u != "" {
				s.Font.Underline = u
			}
			if fo["strike"] == true {
				s.Font.Strike = true
			}
			if sz := num(fo["size"]); sz > 0 {
				s.Font.Size = sz
			}
			if n := str(fo["name"]); n != "" {
				s.Font.Family = n
			}
			if c := str(fo["color"]); c != "" {
				s.Font.Color = c
			}
		}
		if c := str(st["fill"]); c != "" {
			s.Fill = excelize.Fill{Type: "pattern", Pattern: 1, Color: []string{c}}
			used = true
		}
		if b := obj(st["border"]); b != nil {
			for _, side := range []string{"left", "right", "top", "bottom"} {
				d := obj(b[side])
				if d == nil {
					d = obj(b["all"])
				}
				if d != nil {
					bb := excelize.Border{Type: side, Style: borderStyle[str(d["style"])], Color: "000000"}
					if c := str(d["color"]); c != "" {
						bb.Color = c
					}
					s.Border = append(s.Border, bb)
				}
			}
			used = true
		}
		al := obj(st["align"])
		if al != nil || strings.Contains(str(cell["v"]), "\n") {
			a := &excelize.Alignment{}
			if h := str(al["h"]); h != "" {
				a.Horizontal = h
				if h == "center_across" {
					a.Horizontal = "centerContinuous"
				}
			}
			if v := str(al["v"]); v != "" {
				a.Vertical = v
				if v == "middle" {
					a.Vertical = "center"
				}
			}
			a.WrapText = al["wrap"] == true || strings.Contains(str(cell["v"]), "\n")
			a.Indent = int(num(al["indent"]))
			if r, ok := al["rotation"]; ok {
				if r == "stacked" {
					a.TextRotation = 255
				} else {
					a.TextRotation = int(num(r))
				}
			}
			a.ShrinkToFit = al["shrink"] == true
			if al["rtl"] == true {
				a.ReadingOrder = 2
			}
			s.Alignment = a
			used = true
		}
		if fm := str(cell["fmt"]); fm != "" {
			s.CustomNumFmt = &fm
			used = true
		}
		if !used {
			styles[key] = 0
			return 0
		}
		id, err := f.NewStyle(s)
		must(err)
		styles[key] = id
		return id
	}
	sheets := arr(kase["sheets"])
	for si, sAny := range sheets {
		sh := obj(sAny)
		name := str(sh["name"])
		if si == 0 {
			must(f.SetSheetName("Sheet1", name))
		} else {
			_, err := f.NewSheet(name)
			must(err)
		}
		if sh["rtl"] == true {
			t := true
			must(f.SetSheetView(name, 0, &excelize.ViewOptions{RightToLeft: &t}))
		}
		if fr := arr(sh["freeze"]); fr != nil {
			rows, cols := int(num(fr[0])), int(num(fr[1]))
			tl, _ := excelize.CoordinatesToCellName(cols+1, rows+1)
			pane := "bottomRight"
			if cols == 0 {
				pane = "bottomLeft"
			} else if rows == 0 {
				pane = "topRight"
			}
			must(f.SetPanes(name, &excelize.Panes{Freeze: true, XSplit: cols, YSplit: rows, TopLeftCell: tl, ActivePane: pane}))
		}
		for i, c := range arr(sh["cols"]) {
			if w := num(obj(c)["width"]); w > 0 {
				col, _ := excelize.ColumnNumberToName(i + 1)
				must(f.SetColWidth(name, col, col, w))
			}
		}
		for _, i := range arr(sh["hidden_cols"]) {
			col, _ := excelize.ColumnNumberToName(int(num(i)) + 1)
			must(f.SetColVisible(name, col, false))
		}
		for r, rowAny := range arr(sh["rows"]) {
			for c, cAny := range arr(rowAny) {
				cell := obj(cAny)
				ref, _ := excelize.CoordinatesToCellName(c+1, r+1)
				v := cell["v"]
				t := str(cell["t"])
				if t == "error" {
					no("error values")
				}
				if t == "date" {
					s := str(v)
					layout := "2006-01-02"
					if strings.Contains(s, "T") {
						layout = "2006-01-02T15:04:05"
					}
					d, err := time.Parse(layout, s)
					must(err)
					v = d
				}
				if fm, ok := cell["f"]; ok {
					must(f.SetCellFormula(name, ref, str(fm)))
				} else if v != nil {
					must(f.SetCellValue(name, ref, v))
				}
				if id := styleFor(cell); id != 0 {
					must(f.SetCellStyle(name, ref, ref, id))
				}
				if l := obj(cell["link"]); l != nil {
					if u := str(l["url"]); u != "" {
						must(f.SetCellHyperLink(name, ref, u, "External"))
					} else {
						must(f.SetCellHyperLink(name, ref, "'"+str(l["sheet"])+"'!"+str(l["cell"]), "Location"))
					}
				}
				if cm := str(cell["comment"]); cm != "" {
					must(f.AddComment(name, excelize.Comment{Cell: ref, Author: "Author", Paragraph: []excelize.RichTextRun{{Text: cm}}}))
				}
			}
		}
		for r, h := range obj(sh["row_heights"]) {
			n, _ := strconv.Atoi(r)
			must(f.SetRowHeight(name, n, num(h)))
		}
		for _, r := range arr(sh["hidden_rows"]) {
			must(f.SetRowVisible(name, int(num(r)), false))
		}
		for _, gAny := range arr(sh["outline_rows"]) {
			g := obj(gAny)
			if g["collapsed"] == true {
				no("collapsed outline rows")
			}
			for r := int(num(g["from"])); r <= int(num(g["to"])); r++ {
				lvl, _ := f.GetRowOutlineLevel(name, r)
				if uint8(num(g["level"])) > lvl {
					must(f.SetRowOutlineLevel(name, r, uint8(num(g["level"]))))
				}
				if g["hidden"] == true {
					must(f.SetRowVisible(name, r, false))
				}
			}
		}
		for _, m := range arr(sh["merges"]) {
			p := strings.Split(str(m), ":")
			must(f.MergeCell(name, p[0], p[1]))
		}
		if af := str(sh["autofilter"]); af != "" {
			must(f.AutoFilter(name, af, nil))
		}
		for _, tAny := range arr(sh["tables"]) {
			t := obj(tAny)
			on := true
			must(f.AddTable(name, &excelize.Table{Range: str(t["range"]), Name: str(t["name"]),
				StyleName: strings.ReplaceAll(str(t["style"]), " ", ""), ShowRowStripes: &on}))
		}
		for _, vAny := range arr(sh["validations"]) {
			v := obj(vAny)
			dv := excelize.NewDataValidation(true)
			dv.Sqref = str(v["range"])
			if str(v["type"]) == "list" {
				var items []string
				for _, s := range arr(v["source"]) {
					items = append(items, str(s))
				}
				must(dv.SetDropList(items))
			} else {
				must(dv.SetRange(int(num(v["min"])), int(num(v["max"])), excelize.DataValidationTypeWhole, excelize.DataValidationOperatorBetween))
			}
			if e := str(v["error"]); e != "" {
				dv.SetError(excelize.DataValidationErrorStyleStop, "Invalid", e)
			}
			must(f.AddDataValidation(name, dv))
		}
		for _, cAny := range arr(sh["cond_formats"]) {
			cf := obj(cAny)
			switch str(cf["type"]) {
			case "cell":
				st := &excelize.Style{}
				if c := str(cf["font_color"]); c != "" {
					st.Font = &excelize.Font{Color: c}
				}
				if c := str(cf["fill"]); c != "" {
					st.Fill = excelize.Fill{Type: "pattern", Pattern: 1, Color: []string{c}}
				}
				id, err := f.NewConditionalStyle(st)
				must(err)
				val := ""
				if s, ok := cf["value"].(string); ok {
					val = `"` + strings.ReplaceAll(s, `"`, `""`) + `"`
				} else {
					val = strconv.FormatFloat(num(cf["value"]), 'f', -1, 64)
				}
				must(f.SetConditionalFormat(name, str(cf["range"]), []excelize.ConditionalFormatOptions{
					{Type: "cell", Criteria: ops[str(cf["op"])], Value: val, Format: &id}}))
			case "color_scale":
				cs := arr(cf["colors"])
				must(f.SetConditionalFormat(name, str(cf["range"]), []excelize.ConditionalFormatOptions{{
					Type: "3_color_scale", Criteria: "=", MinType: "min", MidType: "percentile", MidValue: "50", MaxType: "max",
					MinColor: "#" + str(cs[0]), MidColor: "#" + str(cs[1]), MaxColor: "#" + str(cs[2])}}))
			default:
				no("conditional format %s", str(cf["type"]))
			}
		}
		if p := obj(sh["print"]); p != nil {
			paper := int(num(p["paper"]))
			orient := str(p["orientation"])
			lay := &excelize.PageLayoutOptions{Size: &paper, Orientation: &orient}
			if p["fit_width"] == true {
				one, zero := 1, 0
				lay.FitToWidth, lay.FitToHeight = &one, &zero
				on := true
				must(f.SetSheetProps(name, &excelize.SheetPropsOptions{FitToPage: &on}))
			}
			must(f.SetPageLayout(name, lay))
			if m := obj(p["margins"]); m != nil {
				l, r, t, b := num(m["left"]), num(m["right"]), num(m["top"]), num(m["bottom"])
				must(f.SetPageMargins(name, &excelize.PageLayoutMarginsOptions{Left: &l, Right: &r, Top: &t, Bottom: &b}))
			}
			if h, ft := str(p["header"]), str(p["footer"]); h != "" || ft != "" {
				must(f.SetHeaderFooter(name, &excelize.HeaderFooterOptions{OddHeader: h, OddFooter: ft}))
			}
			q := "'" + name + "'!"
			abs := func(rg string) string {
				pp := strings.Split(rg, ":")
				out := []string{}
				for _, x := range pp {
					m := cellRe.FindStringSubmatch(x)
					out = append(out, "$"+m[1]+"$"+m[2])
				}
				return strings.Join(out, ":")
			}
			if a := str(p["area"]); a != "" {
				must(f.SetDefinedName(&excelize.DefinedName{Name: "_xlnm.Print_Area", RefersTo: q + abs(a), Scope: name}))
			}
			if rr := arr(p["repeat_rows"]); rr != nil {
				must(f.SetDefinedName(&excelize.DefinedName{Name: "_xlnm.Print_Titles",
					RefersTo: fmt.Sprintf("%s$%d:$%d", q, int(num(rr[0])), int(num(rr[1]))), Scope: name}))
			}
			for _, b := range arr(p["h_breaks"]) {
				must(f.InsertPageBreak(name, fmt.Sprintf("A%d", int(num(b))+1)))
			}
			for _, b := range arr(p["v_breaks"]) {
				col, _ := excelize.ColumnNumberToName(int(num(b)) + 1)
				must(f.InsertPageBreak(name, col+"1"))
			}
		}
	}
	for _, nAny := range arr(kase["names"]) {
		n := obj(nAny)
		must(f.SetDefinedName(&excelize.DefinedName{Name: str(n["name"]), RefersTo: strings.TrimPrefix(str(n["ref"]), "=")}))
	}
	must(f.SaveAs(os.Args[2]))
}
