---
name: fetlar
description: Read Word, Excel and PowerPoint files (.docx .xlsx .pptx and their macro and template variants, old .xls, and .csv .tsv .html) as Markdown, plain text or JSON; write CSV, Excel (.xlsx) and Word (.docx) files and fill Word or Excel templates; compare two versions of a Word file, workbook or CSV; change one thing in a Word, Excel or PowerPoint file in place; and search the user's indexed Office files, with the Fetlar tool. Use whenever a task needs the content of an Office file, for example to summarise, quote, translate or extract tables, numbers or speaker notes, or to feed documents to an AI or search pipeline; whenever the user asks what changed between two versions of a document or spreadsheet; whenever they want to change a date, a figure or a word in an existing file without breaking the rest; whenever they want to find which of their files mentions something; and whenever a task should produce a spreadsheet, a CSV or a Word document, especially with Arabic or right-to-left text. Not for PDFs or images.
---

# Fetlar: read and write Office files

Fetlar reads the file's own XML, so the output is what the author sees: headings, real list numbers
(`3.2.1`, `(b)`, Arabic letters), tables with merged cells, numbers formatted the way Excel shows them
(`1,250.00`, `15%`, `01/03/2026`), footnotes, charts as data tables and speaker notes. Hidden text and hidden
sheets, rows, columns and slides are left out unless asked for (`hidden`); deleted tracked changes and comments
are left out unless you ask for `marks` (see Colours, comments and edits). It runs locally and
never sends files anywhere. It does no OCR: text inside pictures is not read.

## Which way to call it

- If the **MCP tools** `describe_office_file` and `read_office_file` are available, use them; `write_office_file` and `describe_write_format` write files (see Writing below), `fill_office_template` fills a template (see Templates below), `compare_office_files` says what changed between two files (see Comparing), `edit_office_file` changes one thing in an existing file (see Editing in place), and `search_office_files`, `index_status` and `index_add_folder` search the user's indexed files (see Searching).
- Otherwise run the **`fetlar` command** in a shell. Check it exists with `fetlar -V`.

## MCP tools

1. `describe_office_file {path, hidden?, marks?}`: kind, pages (the Word document, each visible sheet or each visible
   slide) with titles, table counts and sizes. Call it first when a file may be large.
2. `read_office_file {path, format?, pages?, notes?, slide_numbers?, hidden?, marks?, formulas?, diagrams?, normalize?, offset?, max_chars?}`:
   - `format`: `markdown` (default), `text` or `json`.
   - `pages`: e.g. `"2"` or `"1-3,7"`. Pages are sheets in Excel and slides in PowerPoint, numbered by
     position; slides or sheets without content are skipped. A Word document is one page.
   - `notes: false` leaves out PowerPoint speaker notes.
   - PowerPoint slide numbers, dates and footers are read as the slides show them; `slide_numbers: false` leaves out the numbers and dates.
   - `hidden: true` includes hidden slides, sheets, rows, columns and Word hidden text. Use it only when the
     user asks about hidden content, and say that the content was hidden.
   - `marks: true` shows what formatting and annotations say (next section). Use it whenever the user asks about
     colours, highlights, status, comments, tracked changes or dropdowns, instead of unzipping the file.
   - `formulas: true` (Excel) shows each cell's formula after its value, `3 ⟨=SUM(A1:B1)⟩`, and JSON adds a `formulas` list to each table. Use it when the user asks how a number is calculated or whether a cell is typed or computed; do not rebuild formulas from the values. Old `.xls` formulas are not read.
   - `diagrams`: flowcharts, connector diagrams and SmartArt are read as steps and links by default (see Diagrams). `"strict"` keeps only links the file states or that touch, `"all"` also keeps links found by position when unsure, `"off"` gives the scattered text.
   - `normalize: "llm"` removes Arabic diacritics, tatweel and invisible characters.
   - Output over `max_chars` (default 60,000) is cut, and the text says which `offset` to call next.
     Prefer `pages` to paging through a huge workbook. Later parts of a cut result come from a cache, so paging is cheap.

## Diagrams

A flowchart, connector diagram or SmartArt comes out as numbered steps:

```text
1. Invoice received → 2
2. Check against PO → 3
3. ◇ Over 10,000? → No: 4 · Yes: 5
```

`n.` is the step, `→ n` a link (`Label: n` when it has a label), `— n` a link without direction, `◇` a decision, `⟨…⟩` a swimlane, and `≈ n` a link Fetlar found by position and the file does not state. Say so when you rely on a `≈` link, and do not invent links: `unresolved` in the JSON counts lines that could not be tied to two shapes. An org chart is a nested `-` list. In JSON a diagram is a block of type `diagram` with `nodes`, `edges` and `lanes`; a chart block may carry `chart` (`chart_type`, axis titles), and a Gantt chart is read as tasks with start, end and duration. Charts also get one caption line (type, title, axis titles) before their table. Shell: `--diagrams strict|all`, `--no-diagrams`.

## Colours, comments and edits (`marks`)

Plain output drops meaning that lives in formatting. When the user asks "what are the blue highlighted points", 
"which rows are red", "what did the reviewer comment", "what was changed", or what a dropdown allows, read with
`marks: true` (shell: `--marks`) and do not parse the XML by hand. Without it the output carries no marks. Two reading changes apply either way: old Word form check boxes show as ☑ or ☐ (which can add a column in a table), and charts drawn in sheets are read as data tables.

- Markdown: highlight `<mark data-color="blue">text</mark>`, run shading `<mark data-fill="D9D9D9 light grey">`, text
  colour `<span data-text-color="C00000 red">`, bold `**x**` and italic `*x*`, tracked changes
  `<ins data-author=".." data-date="..">new</ins>` and `<del ..>old</del>`. A comment is `[^c1]` after the text it
  covers (Word) or after the cell (Excel), with `[^c1]: author (date): text (on: "covered text")` at the end of the
  page or sheet.
- Table cells (Word and Excel) get markers after the text: `[fill:FF0000 red]`, `[color:9C0006 red]` for the font,
  and `[rule:cellIs greaterThan 100]` when a conditional formatting rule gives the fill now. Colours are RRGGBB
  (theme and indexed colours resolved) with a plain name; read a status colour from the fill, and say which
  colour you saw rather than guessing what it means.
- Excel also lists dropdowns as notes (`Dropdown B2:B9: Yes | No | Maybe`; a list on another sheet is named, not
  expanded), conditional formatting rules it could not apply, hyperlink targets as `[text](url)`, and picture
  alt text as `![alt]()` (also in Word and PowerPoint). Equations come out as text: `(a)/(b)`, `E=mc^2`.
- JSON: a block has `marks` (`{start, end, text, highlight?, color?, shading?, bold?, italic?, change?: {kind:
  "ins"|"del", author, date}, comment?, link?}`; `start` and `end` are character offsets into the block `text`; a
  deletion has `start == end` and its text in `text`), a table has `cell_marks` (`{row, col, fill?, fill_name?,
  color?, rule?, link?, comments?, marks?}`), a page has `comments` (`{id, author, date, text, anchor?, cell?,
  reply_to?}`), and dropdowns and rules are blocks with `validation` or `conditional_format`.
- PowerPoint with `marks`: comments with replies (`Author (date): text (on: "shape")`, `[^c1]` after the shape's text), text and shape colours as `<span data-text-color>` and `<mark data-fill>`, highlights, bold and italic, and the animation order as a note line (`Animation order: 1. Title; 2. Chart (with previous)`; JSON `animation`), plus video and audio clips (`media`: embedded or linked, never followed). Ask for the order in which things appear on a slide only with `marks`.
- Word with `marks` also shows watermarks (`[watermark: DRAFT]`; JSON `watermark`). Excel dropdowns whose list is on another sheet or in a defined name show their options (the first 100, then `… (+N)`).
- Check boxes (legacy form fields and content controls) always show their state as ☑ or ☐, with or without `marks`.

## Comparing two versions

- MCP: `compare_office_files {old_path, new_path, formatting?, hidden?, max_changes?, offset?}`. It returns a summary
  line and the changes as JSON; when the result is cut, call again with the `offset` it gives.
- Shell: `fetlar diff old.docx new.docx` (text), `-f markdown` or `-f json`. `--highlight-xlsx out.xlsx` writes a
  copy of the new workbook with changes coloured and a "Changes" sheet; `--report out.docx` writes the comparison as
  a Word document (`--lang ar` writes it in Arabic, right to left). Neither ever overwrites the inputs.
- Pairs that compare: Word with Word; .xlsx or .xls with .xlsx or .xls; .csv or .tsv with .csv or .tsv. PowerPoint is
  not supported yet; any other pair is refused: tell the user, do not compare the Markdown yourself instead.
- Word changes come with the heading they are under, changed words marked, and moved paragraphs reported as moved.
  Excel compares the value Excel shows and the formula, so an inserted row does not make every row below look
  changed. Formatting-only changes are left out unless `formatting` / `--formatting` is set.
- Start the answer with the summary (how many changed, added, removed, moved), then the changes that matter to the
  user's question, each with where it is (heading, sheet and cell).

## Editing in place

Use it to change one thing in a real file (a date in a contract, a figure in a budget, a word on a slide) without rewriting the rest. Do not rebuild the file with the writers for this: the file's styles, formulas, comments and layout would be lost.

- MCP: `edit_office_file {path, output, edits, overwrite?, track?, author?}`. It writes a NEW file (same kind and extension) inside the allowed folders and never changes `path`. `edits` is a list, applied in order: `{"op":"replace","find":"30 days","with":"45 days","expect":1}` (Word, PowerPoint; `slide` or `notes` limit it), `{"op":"set","cell":"Budget!C14","value":125000}` or `{"op":"set","cell":"B3","formula":"SUM(B1:B2)"}` (Excel; formula without `=`), `{"op":"insert_paragraph_after","find":...,"text":...}`, `{"op":"delete_paragraph","find":...}`, `{"op":"insert_row_after","find":...,"cells":[...]}`, `{"op":"comment","find":...,"text":...}`, `{"op":"accept_changes"}`, `{"op":"reject_changes"}` (Word).
- Shell: `fetlar edit contract.docx --replace "30 days" "45 days" -o contract-v2.docx`, `fetlar edit budget.xlsx --set "Budget!C14=125000" --set "B3==SUM(B1:B2)" --in-place`, `fetlar edit deck.pptx --replace 2025 2026 --slide 4 -o deck-2026.pptx`, `--edits changes.json`, `--dry-run` to preview. Add `-f json` for a machine-readable report.
- Word edits are TRACKED CHANGES (author "AI (Fetlar)" over MCP, "Fetlar" or `--author` in the shell) unless `track: false` / `--no-track`. Keep them tracked unless the user asks otherwise, and tell them to review the changes in Word. PowerPoint has no tracked changes; the report says the edit is direct.
- Matching is exact and case-sensitive on the text people see, may cross runs of different formatting, and never crosses a paragraph. Use `expect` (`--expect N`) when you know how many matches there should be. All edits are all-or-nothing: if one cannot apply (no match, ambiguous, wrong `expect`), nothing is written and you get the reason; fix the text and call again.
- The reply lists what each edit did and what a comparison finds between old and new; check it against what the user asked. Excel recalculates when the user opens the file, so values you set do not update dependent cells until then.
- Macro files (`.docm`, `.xlsm`, `.pptm`) are refused over MCP: tell the user, and let them run `fetlar edit` themselves (it warns that macros are kept unchanged and not checked). A digitally signed file is refused unless the user chooses `--force`, which breaks the signature.

## Searching the user's files

- Only folders the user indexed are searched (`fetlar index add FOLDER`). Call `index_status` when unsure
  what is indexed; if nothing is, tell the user how to add a folder instead of reading files one by one.
- MCP: `search_office_files {query, types?, limit?}`: all words must be in the same sheet, slide or section;
  `"quotes"` for a phrase. Arabic spellings and digits are folded (احمد finds أحمد, ٦٠ finds 60). Each hit names the
  file and the sheet, slide or section; open it with `read_office_file` (with `pages`) before quoting it.
- `index_add_folder {path}` works only inside a folder the user allowed for AI tools; if it is refused, tell the user
  to allow one (`fetlar index mcp-allow FOLDER`) rather than trying another path.
- A hit in a spreadsheet names the cell (`Budget!C14`), also for old `.xls` files. Indexing memory is bounded (512 MB by default; `fetlar index add FOLDER --memory-mb MB` or `FETLAR_INDEX_MEMORY_MB`).
- Shell: `fetlar search budget 2026`, `fetlar search "exact phrase" --type docx,xlsx`, `--json` for tools.
  `fetlar index status` shows what is indexed.

## Templates or write? (MCP)

- The user has a designed Word or Excel file (a letter, certificate, invoice, report, form) and wants it filled
  with data: use `fill_office_template`. The file keeps its own styles, headers, numbering and page setup, so the
  result looks like the original. Call `describe_write_format {kind: "template"}` once for the syntax, then
  `fill_office_template {template, data, path, overwrite?, missing?}`.
- The user wants a new file from nothing, or no template exists: use `write_office_file`. To make a reusable
  template, write it with `write_office_file` and put `{{name}}`, `{{#items}}...{{/items}}` and
  `{{?paid}}...{{/paid}}` in its text.
- One output per call. For a mail merge or one file per record, call it once per record, with that record's
  values as `data` and its own `path`; do not put all records in one call unless one file should list them
  (then use a `{{#items}}` loop).
- The output is the template's kind: `.docx` from `.docx`/`.dotx`, `.xlsx` from `.xlsx`/`.xltx`. Macro-enabled files
  are refused. The template must be inside the allowed folder like the output; a link, a file outside it or a
  macro file is refused: tell the user.
- Without `missing`, a placeholder with no value is an error listing every one with its place; add the values to
  `data` rather than hiding them with `missing: "empty"`, unless the user said a value may be blank.
- Values are text; do not try to send formulas or markup in them. Pictures only as `data:image/png;base64,...`
  values. The reply lists warnings (a `{{` in a header, a link to outside the file that was removed): report
  them to the user, and compare the read-back with what they asked for.

## Writing files (MCP)

1. Call `describe_write_format {kind}` (csv, tsv, xlsx, docx) once, then `write_office_file {path, content, kind?,
   overwrite?, options?}`. `content` is the JSON the format description gives; the reply shows the absolute path,
   the size and what Fetlar reads back from the file. Compare the read-back with what the user asked for.
2. Choose the kind:
   - **xlsx** for anything Excel users will open: Arabic or other non-Latin text, leading zeros (`"t": "text"`),
     long digit strings (IBANs, phone numbers), dates (`"t": "date"` with a `fmt`), number formats, formulas
     with a stored result (`{"f": "SUM(B2:B9)", "v": 1234}`), several sheets, styles. Use `"rtl": true` on the sheet
     for Arabic. `"auto_width": true` sizes columns to their text; `charts` (bar, column, line, pie, scatter,
     area) and `images` (PNG, JPEG, GIF with `alt`) go on a sheet. Formulas are checked (no IMAGE, WEBSERVICE,
     INDIRECT, other workbooks, or sheets that do not exist), in the shell too.
   - **csv** only for plain data another program reads. Keep the byte order mark (the default), or Excel garbles
     Arabic. Excel strips leading zeros and reformats long numbers and dates in a CSV; switch to xlsx for those.
   - **docx** for documents: headings, paragraphs, lists, tables, headers and footers, pictures. Set top-level
     `"rtl": true` for Arabic or Hebrew documents. When the text is already Markdown, pass it as `markdown`
     (a string) instead of `content`, with an optional `style` object (`defaults`, `styles`, `headers`,
     `footers`, `properties`, page setup, `table` defaults, `embed_fonts`) for a brand look. Table looks go on the
     table (`header_shading`, `header_color`, `band_shading`, `cell_padding`, `font_size`, `"widths": "auto"`),
     not on every cell. `embed_fonts` (.ttf files) makes brand fonts travel with the file; a reply warning means
     a named font is neither installed nor embedded. Numbered headings: `"heading_numbers": "1.1"`; a draft
     stamp: `"watermark": "DRAFT"`; a callout: a `text_box` block. Pictures are data URIs or files, never URLs.
     Markdown keeps footnotes, HTML tables, `{#id}` headings and `#id` links; anything it cannot keep is
     listed under `Warnings` in the reply, so read them.
3. Paths are inside the allowed folder (the server's working directory unless `FETLAR_MCP_WRITE_ROOTS` says
   otherwise). An existing file is replaced only with `overwrite: true`: ask the user before replacing one.
   If a write is refused as outside the allowed folder, tell the user instead of looking for another route.
4. Errors name the path to the bad value (`content.sheets[0].rows[3][2].fmt`) and list the valid keys; fix the
   content and call again.

```json
{"path": "budget.xlsx", "content": {"sheets": [{"name": "الميزانية", "rtl": true, "rows": [
  [{"v": "البند", "bold": true}, {"v": "المبلغ", "bold": true}],
  ["الرواتب", {"v": 250000, "fmt": "#,##0"}],
  ["الإجمالي", {"f": "SUM(B2:B2)", "v": 250000, "fmt": "#,##0"}]]}]}}
```

```json
{"path": "plan.docx", "content": {"rtl": true, "blocks": [
  {"type": "heading", "level": 1, "text": "خطة الطوارئ"},
  {"type": "paragraph", "text": "تهدف هذه الخطة إلى حماية الموظفين."},
  {"type": "table", "header_rows": 1, "rows": [["المسؤول", "الهاتف"], ["مدير الأمن", "0112345678"]]}]}}
```

```json
{"path": "names.csv", "content": {"rows": [["الاسم", "المدينة"], ["علي", "الرياض"]]}}
```

From a shell the same content is written with `fetlar write content.json -o out.xlsx` (add `--safe` for Word
content you do not trust, `--guard-formulas` for CSV; `--verify` prints the file read back), Markdown with
`fetlar write report.md -o report.docx --style brand.json`, the format of each kind is printed by
`fetlar write --format docx`, and a template is filled with
`fetlar fill template.docx data.json -o out.docx` (see `fetlar fill --help` for the tag syntax).

## Command line

```sh
fetlar report.docx                    # Markdown to stdout
fetlar budget.xlsx -t text            # plain text
fetlar deck.pptx -t json              # pages and typed blocks; tables as rows
fetlar deck.pptx --no-notes           # without speaker notes
fetlar deck.pptx --no-slide-numbers   # without the slide numbers and dates the slides show
fetlar budget.xlsx --hidden           # also hidden sheets, rows and columns (and hidden slides, Word hidden text)
fetlar plan.docx --marks              # highlights, colours, cell fills, comments, tracked changes, dropdowns, watermarks
fetlar budget.xlsx --formulas         # each cell's formula after its value
fetlar deck.pptx --marks              # comments, colours, animation order
fetlar flow.pptx --diagrams strict    # only links the file states (default: on; --no-diagrams turns it off)
fetlar edit budget.xlsx --set "Budget!C14=125000" -o budget-v2.xlsx   # change one cell (see Editing in place)
fetlar letter.docx --normalize llm    # cleaner Arabic for models
fetlar huge.xlsx --max-cells 200000   # read fewer cells; the rest is cut off with a note
fetlar report.docx -o report.md       # write to a file
fetlar huge.xlsx --timeout 60        # give up after 60 seconds (exit code 75)
fetlar docs/ -o out/                  # every Office file in a folder -> out/<name>.md, on all cores
fetlar a.docx b.xlsx -t json -o out/  # several files -> out/a.json, out/b.json
fetlar data.csv                       # CSV, TSV and HTML are read into the same structure
fetlar diff old.xlsx new.xlsx         # what changed (see Comparing)
fetlar search "notice period"         # find it in the indexed files (see Searching)
fetlar update                         # install the latest version (only when the user asks)
```

With several inputs or a folder, `-o` is the output folder; each failure is reported on stderr with its
path, the other files are still converted, and the exit code is that of the first input that failed.

For a big file, check its size first (`fetlar huge.xlsx | wc -c`) and read parts with `head`, or use JSON
and pick pages, instead of printing everything into the conversation.

## Reading the output

- Markdown: each Excel sheet starts with `## <sheet name>`; slides and sheets are separated by `---`.
- Text: pages are separated by a form feed (`\f`), which terminals do not show.
- JSON: `{"kind", "pages": [{"page", "title", "blocks": [...]}], "warnings"?}`. Block `type` is `heading`
  (with `level`), `paragraph`, `list_item` (`level`, `ordered`, `label`), `table` or `chart` (`rows`, a chart
  also has `title`), `note` (speaker notes), `footnote`, `header`, `footer`, or `image` (only with `--images`).
- Right-to-left tables come out as HTML tables in Markdown, because pipe tables cannot mark direction.
- A workbook over the cell limit is cut off, and both the output and stderr say so. Mention this to the user.

## When it fails

| Exit code | Meaning | What to do |
|---|---|---|
| 65 | Not a readable Office file: damaged, password-protected, old binary format, or not Office at all | Old `.xls` is read directly. For `.doc` or `.ppt`, convert first if LibreOffice is installed: `soffice --headless --convert-to docx file.doc` (or `pptx`). For a password-protected file, ask the user for an unprotected copy. |
| 66 | The input file cannot be opened | Check the path. |
| 74 | The output file cannot be written | Check the `-o` path. |
| 75 | Over a safety limit (expanded size or number of parts), or slower than `--timeout` | Tell the user the file is too large to read safely. |

Never guess at content Fetlar could not read. If the file holds mostly pictures (for example scanned pages
pasted into Word), say that the text is in images and Fetlar does not OCR.
