## template

`fill_office_template` fills a designed Word or Excel file that has `{{placeholders}}` typed into it. Arguments: `template` (a .docx, .dotx, .xlsx or .xltx file inside the allowed folder), `data` (an object), `path` (the output, .docx for a Word template and .xlsx for an Excel one; it follows the rules of write_office_file), `overwrite`, `missing` (`"error"` lists every placeholder without data, with its place in the template; `"empty"` replaces it with nothing; `"leave"` keeps the `{{text}}`). It makes one file per call: for a mail merge, call it once per record, with that record's values as `data`. A template can be a file the user made in Word or Excel, or one you create with write_office_file (put the `{{tags}}` in the text, as the examples below do) and fill right away.

Placeholders (in Word: body, tables, headers, footers, footnotes and text boxes; in Excel: cells):

| Write | It does |
|---|---|
| `{{name}}` `{{customer.address.city}}` `{{items.0.name}}` | a value (names may be Arabic: `{{اسم}}`); looked up in the current loop item, then the outer ones, then `data` |
| `{{.}}` `{{$.company}}` | the current loop item; `data` itself |
| `{{@index}}` `{{@number}}` `{{@first}}` `{{@last}}` `{{@count}}` `{{@today}}` | in a loop: position from 0, from 1, first, last, how many; today's date (UTC) |
| `{{#items}} ... {{/items}}` | repeat; an empty list repeats nothing; `{{else}}` inside shows something instead |
| `{{?paid}} ... {{else}} ... {{/paid}}` `{{^paid}} ... {{/paid}}` | show if true (not null, false, 0, empty text or list); `^` is the opposite |
| `{{?total > 1000}}` `{{?status == "open"}}` | one comparison: `==` `!=` `>` `>=` `<` `<=` |
| `{{amount \| number:"#,##0.00"}}` | formatters, chained left to right |
| `{{%logo \| width:"4cm"}}` | a picture (Word only); the value of `logo` in `data` must be `"data:image/png;base64,..."` (PNG, JPEG, GIF or BMP; no file paths or URLs) |
| `{{! note }}` `\{{` | a comment (removed); a literal `{{` |

Formatters: `number:"fmt"` (an Excel number format: `#,##0.00`, `0.0%`), `date:"fmt"[:"ar"]` (`dd/mm/yyyy`, `d mmmm yyyy`; `ar` for Arabic month names), `hijri:"fmt"[:"en"]` (`d mmmm yyyy` gives `12 رمضان 1447`), `digits:"arabic"` (or `persian`, `latin`), `upper`, `lower`, `trim`, `default:"-"`, `join:", "`, `yesno:"نعم":"لا"`, `count`. A date in `data` is text `"2026-03-01"` (or `"2026-03-01T13:45:00"`) or an Excel serial number. Curly quotes are accepted.

Word: put `{{#items}}` and `{{/items}}` in paragraphs of their own to repeat what is between them, or in two cells of one table row to repeat the row. Right-to-left, bold and size of the template are kept; an Arabic value in a Latin run gets Arabic formatting. Excel: put `{{#items}}` in a cell of the first row to repeat and `{{/items}}` in a cell of the last (they may share a row, one in each cell); rows below move down and formulas, merges, formats and names that point at them follow, and a relative row reference in a repeated formula moves with each copy (`B3*C3` becomes `B4*C4`). A cell that is only `{{value}}` gets a typed value: a JSON number is a number, `true` a boolean, an ISO date text a date, anything else text; add a number format to the cell for display. Formulas are recalculated when the file is opened (a read-back by Fetlar shows them empty).

Safety: values are always data, never formulas, markup or placeholders (`=cmd|...`, `<w:p>` and `{{x}}` in a value stay as typed text). A placeholder inside a formula is refused. Links to anything outside the template file (attached templates, remote pictures, embedded objects, DDE and INCLUDETEXT fields, other workbooks, data connections) are removed or refused (the template package is parsed; only known-safe relationship types are kept, and parts nothing refers to are left out), formulas in an Excel template go through the same check as formulas written by write_office_file, and the reply lists them under Warnings with their kind (`unfilled`: a `{{` in a place that is not filled, such as an Excel header, footer or sheet name, a note or a Word comment; `external`), location (the part of the file) and message. Macro-enabled files are refused. Limits: loop iterations, value length, picture size, template and output size (see the error text when one is hit).

Examples: each has a `template` (the content for write_office_file, which makes the template) and `data` (for `fill_office_template`).

A Word letter in Arabic with a Hijri date, a condition, a loop and Arabic digits:

```json
{
  "template": {
    "kind": "docx",
    "rtl": true,
    "blocks": [
      {"type": "heading", "level": 1, "text": "خطاب رسمي"},
      {"type": "paragraph", "text": "التاريخ: {{date | hijri:\"d mmmm yyyy\"}} هـ الموافق {{date | date:\"dd/mm/yyyy\"}}"},
      {"type": "paragraph", "text": "السيد/ {{name}} المحترم"},
      {"type": "paragraph", "text": "{{?vip}}نشكركم على ثقتكم الدائمة.{{else}}نرحب بكم عميلاً جديداً.{{/vip}}"},
      {"type": "paragraph", "text": "{{#orders}}"},
      {"type": "paragraph", "text": "{{@number}}. {{item}}: {{amount | number:\"#,##0.00\"}} ر.س"},
      {"type": "paragraph", "text": "{{/orders}}"},
      {"type": "paragraph", "text": "رقم الطلب: {{ref | digits:\"arabic\"}}"}
    ]
  },
  "data": {
    "date": "2026-03-01", "name": "سارة الأحمد", "vip": true, "ref": 4021,
    "orders": [{"item": "طابعة", "amount": 1250.5}, {"item": "حبر", "amount": 99}]
  }
}
```

An Excel report with a repeated row and formulas (the total's range grows with the rows):

```json
{
  "template": {
    "kind": "xlsx",
    "sheets": [{
      "name": "Report",
      "rtl": true,
      "rows": [
        [{"v": "{{title}}", "bold": true, "size": 14}],
        [{"v": "الصنف", "bold": true}, {"v": "الكمية", "bold": true}, {"v": "السعر", "bold": true}, {"v": "الإجمالي", "bold": true}],
        ["{{#items}}{{name}}", "{{qty}}", {"v": "{{price}}", "fmt": "#,##0.00"}, {"f": "B3*C3", "v": 0, "fmt": "#,##0.00"}, "{{/items}}"],
        [{"v": "الإجمالي", "bold": true}, null, null, {"f": "SUM(D3:D3)", "v": 0, "fmt": "#,##0.00", "bold": true}]
      ]
    }]
  },
  "data": {
    "title": "تقرير المبيعات",
    "items": [{"name": "قلم", "qty": 10, "price": 2.5}, {"name": "دفتر", "qty": 3, "price": 12}]
  }
}
```

A table row that repeats in Word, with a missing value left empty (pass `missing: "empty"`):

```json
{
  "template": {
    "kind": "docx",
    "blocks": [
      {"type": "paragraph", "text": "Invoice {{number}} for {{customer.name}} ({{customer.phone | default:\"no phone\"}})"},
      {"type": "table", "header_rows": 1, "rows": [["Item", "Qty"], ["{{#lines}}{{name}}", "{{qty}}{{/lines}}"]]},
      {"type": "paragraph", "text": "Note: {{note}}"}
    ]
  },
  "missing": "empty",
  "data": {"number": "INV-7", "customer": {"name": "Omar"}, "lines": [{"name": "Desk", "qty": 2}, {"name": "Chair", "qty": 4}]}
}
```
