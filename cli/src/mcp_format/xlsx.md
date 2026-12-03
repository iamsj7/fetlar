## xlsx

Most used keys: sheet `name`, `rows`, `rtl`, `freeze`, `cols` (`{"width": 20}` or `{"width": "auto"}`), `auto_width`, `merges`, `autofilter`; cell `v`, `f` with `v`, `t` (`"date"`, `"text"`), `fmt`, `bold`, `fill`, `wrap`; `charts` and `images` on a sheet.

```json
{
  "kind": "xlsx",
  "properties": {"title": "الميزانية", "author": "Finance"},
  "sheets": [
    {
      "name": "الميزانية",
      "rtl": true,
      "freeze": [1, 0],
      "cols": [{"width": 24}, {"width": 16}, {"width": 30}],
      "rows": [
        [{"v": "البند", "bold": true, "fill": "D9E2F3"}, {"v": "المبلغ", "bold": true, "fill": "D9E2F3"}, {"v": "ملاحظات", "bold": true, "fill": "D9E2F3"}],
        ["الرواتب", {"v": 250000, "fmt": "#,##0"}, "تشمل البدلات (Allowances)"],
        ["الإيجار", {"v": 48000, "fmt": "#,##0"}, "عقد رقم 2026/15"],
        [{"v": "الإجمالي", "bold": true}, {"f": "SUM(B2:B3)", "v": 298000, "fmt": "#,##0", "bold": true}, null]
      ]
    }
  ]
}
```

File: `sheets` (required, each with `rows`), `properties` (`title`, `author`, `subject`, `keywords`, `comments`, `company`, `created`), `date1904`, `names` (defined names: `[{"name": "Total", "ref": "=Budget!$B$4"}]`).

Sheet: `name` (at most 31 characters, none of `[ ] : * ? / \`), `rows`, `rtl` (right-to-left sheet: use it for Arabic), `cols` (a list by column position: `{"width": 20, "hidden": true}`; `{"width": "auto"}` sizes that column to its text), `auto_width` (true: every column without a width of its own is sized to its text; widths are 8.43 to 80 characters), `freeze` (`[rows, columns]`), `merges` (`["A1:C1"]`), `autofilter` (`"A1:C10"`), `row_heights` (`{"2": 24}`, rows counted from 1, points), `hidden_rows` (rows from 1), `hidden_cols` (columns from 0), `state` ("hidden"), `tab_color` (RRGGBB), `gridlines` (false hides them), `tables` (`[{"range": "A1:C4", "name": "Sales", "style": "Table Style Medium 2", "columns": ["Item", "Qty", "Price"]}]`: an Excel table whose header row is the first row of the range; the header cells must be text equal to `columns`), `validations` (`{"range": "B2:B9", "type": "list", "source": ["Yes", "No"]}` or `{"range": "C2:C9", "type": "whole", "min": 0, "max": 100, "error": "0 to 100"}`), `cond_formats` (`{"range": "B2:B9", "type": "cell", "op": ">", "value": 100, "font_color": "9C0006", "fill": "FFC7CE"}` or `{"range": "B2:B9", "type": "color_scale", "colors": ["F8696B", "FFEB84", "63BE7B"]}`), `print` (`orientation`, `paper` (9 is A4), `fit_width`, `repeat_rows` `[first, last]`, `margins`, `header`, `footer` such as `"&CPage &P of &N"`, `area`), `images`, `charts`.

`images`: `[{"src": "logo.png", "at": "B2", "width_px": 200, "alt": "Company logo"}]`. `src` is a path (relative to the allowed folder) or a base64 `data:image/png;base64,...` URI; PNG, JPEG or GIF; web addresses are refused. Size it with `width_px` and/or `height_px` (one given scales the other; none keeps the picture's own size) or cover cells with `"to": "F12"` (the last cell covered, instead of a size). Always give `alt`.

`charts`: `[{"type": "column", "title": "Sales", "at": "E2", "to": "L18", "series": [{"name": "Sales", "categories": "Data!A2:A7", "values": "Data!B2:B7"}], "legend": "bottom", "x_title": "Month", "y_title": "SAR"}]`. `type`: `bar` (horizontal), `column`, `line`, `pie`, `scatter` (categories are the x values), `area`. Ranges are one row or column of a sheet of this workbook (`Data!B2:B7`, `'My Sheet'!B2:B7`); categories and values have the same length; a `name` that looks like `Data!B1` follows that cell. A pie has one series. `at`, then `to` (last cell covered) or `width_px`/`height_px` (default 480 x 288). `legend`: bottom, top, left, right, none (default: right for a pie or several series, none for one). `stacked`: true or `"percent"` (bar, column, line, area). Series take a `color` (RRGGBB). The chart reads the cells' values when it is written, so every range cell should have its value (a formula with `v`).

Row: a list of cells, or `{"cells": [...], "height": 30, "hidden": true}`.

Cell: a string, number, boolean or null, or an object:
- `v` the value; `t` the type: `"date"` (v is an ISO date "2026-03-01" or "2026-03-01T13:45:00"; give a `fmt`), `"text"` (keep a number-like value as text: "00123", "966501234567"), `"number"` (v is a numeric string), `"error"` (v is an error such as "#DIV/0!").
- `f` a formula without the leading `=`, with `v` as its stored result (Excel shows `v` until it recalculates, and readers that do not calculate show only `v`; always give it). Use English function names and commas as separators.
- `fmt` the number format: `"#,##0.00"`, `"0.0%"`, `"dd/mm/yyyy"`, `"#,##0.00 \"SAR\""`, `"[$SAR] #,##0.00"`, `"0000"`, `"@"`.
- Formatting (flat keys or inside `"style": {...}`): `bold`, `italic`, `underline` (true or "double"), `strike`, `size`, `font`, `color` and `fill` (RRGGBB), `align` (left, center, right, justify, fill, centerContinuous), `valign` (top, center, bottom), `wrap`, `indent`, `rotate` (degrees), `rtl`, `border` (thin, medium, thick, dashed, dotted, double, hair) with `border_color`, `locked`.
- `link`: `{"url": "https://example.com"}` (http, https and mailto only) or `{"sheet": "Data", "cell": "A1"}`; `comment`: the text of a note.

Rules: dates are numbers underneath, so write them with `"t": "date"` and a `fmt`, not as plain text. Percentages are fractions (0.256 with `0.0%`). A cell holds at most 32,767 characters. Formulas are checked: only functions that compute from values are written (math, statistics, text, date, lookup including XLOOKUP, FILTER, SORT and UNIQUE, logical, financial). Refused: IMAGE, WEBSERVICE, FILTERXML, RTD, CALL, REGISTER, INDIRECT, CELL, INFO, cube functions, unknown functions, DDE (`cmd|...`), references to other workbooks (`[1]Sheet!A1`, `'C:\\dir\\[b.xlsx]S'!A1`) and HYPERLINK to anything but http, https, mailto or `#place`. Defined names (`names[].ref`), validation list sources (a text `source`) and `print.area` take only a plain reference such as `Sheet1!$A$1:$B$9` to a sheet of this workbook; every `Sheet!` prefix in a formula must name a sheet in `sheets`. Only ASCII spaces and letters, digits and Arabic or other scripts' letters are allowed outside quotes in a formula; HYPERLINK's first argument must be one literal, and a `#` target a plain reference; mailto links take only subject, body, cc and bcc. Table references (`Sales[Qty]`, `Sales[[#Headers],[Qty]]`, `[@Qty]`) need the table in `tables` and hold only column names and the items #All, #Data, #Headers, #Totals, #This Row; quotes, operators (including `-`) and parentheses inside brackets are refused. Unclosed quotes, brackets and parentheses are refused, not formulas or names; give a validation list as an array of choices instead.

Formula example with a stored result, a date and text that must stay text:

```json
{
  "sheets": [
    {
      "name": "Orders",
      "autofilter": "A1:D4",
      "rows": [
        ["Order", "Date", "Qty", "Phone"],
        ["A-1", {"v": "2026-03-01", "t": "date", "fmt": "dd/mm/yyyy"}, 3, {"v": "00966501234567", "t": "text"}],
        ["A-2", {"v": "2026-03-02", "t": "date", "fmt": "dd/mm/yyyy"}, 5, {"v": "00966507654321", "t": "text"}],
        ["Total", null, {"f": "SUM(C2:C3)", "v": 8, "bold": true}, null]
      ]
    }
  ]
}
```

A chart and a picture (the picture is a 1x1 PNG here; use a real one):

```json
{
  "sheets": [
    {
      "name": "Data",
      "auto_width": true,
      "rows": [
        [{"v": "Month", "bold": true}, {"v": "Sales", "bold": true}],
        ["Jan", {"v": 120, "fmt": "#,##0"}],
        ["Feb", {"v": 150, "fmt": "#,##0"}],
        ["Mar", {"v": 90, "fmt": "#,##0"}]
      ],
      "charts": [
        {"type": "column", "title": "Sales by month", "at": "D2", "to": "K16", "legend": "none", "y_title": "Sales",
         "series": [{"name": "Sales", "categories": "Data!A2:A4", "values": "Data!B2:B4"}]}
      ],
      "images": [
        {"src": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==", "at": "D18", "width_px": 80, "alt": "Company logo"}
      ]
    }
  ]
}
```
