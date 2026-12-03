## csv and tsv

```json
{"rows": [["name", "city", "amount"], ["علي", "الرياض", 1250.5], ["Sara", null, true]]}
```

- `rows`: a list of rows; a row is a list of cells. A cell is a string, a number (written exactly as given), a boolean (TRUE or FALSE) or null (empty). Nothing else (no objects, no formulas, no styles). Rows may have different lengths.
- Kind `tsv` is the same with tabs. No header handling: the first row is just a row.
- Options (`options` argument): `delimiter` (one of `,` `;` `|` space or "tab"; default comma, tab for tsv and utf-16le), `bom` (default true: a UTF-8 byte order mark, which Excel needs to read Arabic; keep it), `encoding` ("utf-8" default, or "utf-16le"), `lf` (LF instead of CRLF).
- The formula guard is always on: text starting with = + - @ is prefixed with `'` (plain numbers such as -3 are left alone) so spreadsheets do not run it. A call cannot turn it off; the person running the server can (`FETLAR_MCP_CSV_GUARD=off`). For real formulas write xlsx.
- Excel strips leading zeros and turns long digit strings and some codes into numbers or dates when it opens a CSV. For those columns write xlsx with `"t": "text"` instead.
