# Writer checks

Acceptance tests and benchmarks for writing Office files (.docx, .xlsx, .csv). They define "production ready"
before any writer code exists, and they run the market's libraries through the same tests so the comparison is
measured, not claimed.

## What a file must pass

| Check | How | Why |
|---|---|---|
| package | zip, `[Content_Types].xml`, every relationship target present, every XML part well formed | the basics |
| schema | Microsoft's Open XML SDK validator (`ooxml-validate/`) reports no errors | Word repairs some broken files silently; the validator does not |
| office | Microsoft Office opens the file without repair and saves its own copy (`office.sh`) | Excel refuses files it would have to repair; the validator misses some of those |
| content | Fetlar reads back the expected text, tables and structure, from the file and from Office's copy | what a reader gets |
| features | XPath assertions hold in the file **and in Office's copy** | Office kept the feature, so it understood it as meant |

Calibration: a deliberately broken .xlsx (bad shared-string index) passes the validator but Excel refuses it; a
deliberately broken .docx (unknown element) opens in Word without a word but fails the validator. Both checks
are needed.

## Setup (macOS)

```sh
# .NET (once), into ~/.dotnet, no admin rights:
curl -fsSL https://dot.net/v1/dotnet-install.sh | bash -s -- --channel LTS --install-dir ~/.dotnet
# the validator:
DOTNET_ROOT=~/.dotnet ~/.dotnet/dotnet build -c Release -o tools/writer-check/ooxml-validate/bin/out tools/writer-check/ooxml-validate
# the Rust writers for the benchmark:
cargo build --release --manifest-path tools/writer-check/rust-bench/Cargo.toml
```

Microsoft Word and Excel for Mac must be installed and signed in. `office.sh` copies files into the apps'
sandbox folders so Office never asks for file access.

## Running

```sh
uv run tools/writer-check/check.py                    # every case, every writer, with Office
uv run tools/writer-check/check.py --no-office        # without Office (seconds)
uv run tools/writer-check/check.py --only docx-arabic
uv run tools/writer-check/check.py --writer 'fetlar=fetlar write {case} -o {out}' --adapters fetlar
uv run tools/writer-check/bench.py                    # speed and memory, 3 runs each
```

A writer under test is any command that takes a case file and writes `{out}`. Exit code 3 means "this case uses
a feature I do not support" and is reported as unsupported, not as a crash. Results go to `out/report.json` and
`out/bench.json`.

## Writing a CSV with Fetlar

```sh
fetlar write case.json -o out.csv                       # UTF-8 with BOM, CRLF, comma
fetlar write case.json -o out.csv --delimiter tab --lf --no-bom
fetlar write case.json -o out.csv --encoding utf-16le       # tab by default
fetlar write case.json -o out.csv --guard-formulas
```

Input is a case file: `{"kind": "csv", "rows": [[...]]}`; cells are strings, numbers (kept as written),
booleans (TRUE/FALSE) or null (empty). Other fields are ignored. Without `kind` the output extension decides.
If a regular file named `write` exists in the current folder, `fetlar write` reads it as before, with a hint
(`fetlar -- write` or `./write` always read). The harness command:

```sh
uv run tools/writer-check/check.py --writer 'fetlar=target/release/fetlar write {case} -o {out}' --writer-kinds csv --adapters fetlar
```

## Writing an XLSX with Fetlar

```sh
fetlar write case.json -o out.xlsx                      # inline strings, deflate level 4
fetlar write case.json -o out.xlsx --shared-strings     # one string table (memory grows with distinct strings)
uv run tools/writer-check/check.py --writer 'fetlar=target/release/fetlar write {case} -o {out}' --writer-kinds xlsx --adapters fetlar
```

The input is the xlsx case format described below, read in two passes: the first collects each sheet's settings,
the second streams the rows. A key the writer does not support exits with code 3 (reported as unsupported).
The benchmark variants are `fetlar` and `fetlar (shared strings)` in `bench.py` (`rust-bench`).

## Writing a DOCX with Fetlar

```sh
fetlar write case.json -o out.docx                      # deflate level 4
fetlar write case.json -o out.docx --compression 6
uv run tools/writer-check/check.py --writer 'fetlar=target/release/fetlar write {case} -o {out}' --writer-kinds docx --adapters fetlar,python-docx
```

The input is the docx case format described below, read in two passes: the first collects what must come before
the body (styles, defaults, lists, headers and footers, each section's page setup, properties), the second streams
the blocks into the writer one at a time. A key the writer does not know exits with code 3 (reported as
unsupported), a wrongly typed value or a duplicate key exits with 65. Picture paths are relative to the JSON file.
The benchmark variant is `fetlar` in `bench.py` (`rust-bench`, `fetlar-docx`).

## Cases

`cases/*.json`: content to write plus what must hold. `kind` is `xlsx`, `docx` or `csv`.

- **xlsx**: `sheets` and `expect` (each sheet's rows as Excel displays them). Everything below is optional, and a
  case that uses none of it is still valid.
  - Sheet: `name`, `rtl`, `cols` (`{width}` per column), `merges`, `freeze` (`[rows, cols]`), `rows` of cells, plus
    `row_heights` (`{"2": 24}`, row number from 1, points), `hidden_rows` (rows from 1), `hidden_cols` (columns
    from 0), `outline_rows` (`{from, to, level, hidden?, collapsed?}`, rows from 1), `autofilter` (`"A1:D10"`),
    `tables` (`{range, name, style, columns}`: an Excel table whose header row is the first row of `range`),
    `validations` (`{range, type: "list", source: [...]}` or `{range, type: "whole", min, max, error?}`),
    `cond_formats` (`{range, type: "cell", op, value, font_color?, fill?}` or `{range, type: "color_scale",
    colors: [low, mid, high]}`), and `print`: `orientation`, `paper` (Excel's number, 9 is A4), `fit_width` (one
    page wide, any number tall), `repeat_rows` (`[first, last]`, rows from 1), `margins` (`left`, `right`, `top`,
    `bottom` in inches), `header` and `footer` (Excel's own codes: `&C&"Arial,Bold"Title`, `&LLeft&CPage &P of &N`),
    `area` (`"A1:D12"`), `h_breaks` (a break after each listed row) and `v_breaks` (after each listed column
    count).
  - Cell: `v` (null or missing: an empty cell that only carries a style), `t` (`date`), `fmt` (number format code),
    `f` (formula, `v` is its stored result; `t: "error"` makes `v` an error value such as `#DIV/0!`), `bold`, and `style`: `font` (`bold`, `italic`, `underline`
    `single`/`double`, `strike`, `size`, `color` as `RRGGBB`, `name`), `fill` (`RRGGBB`, solid), `border`
    (`all`, `left`, `right`, `top`, `bottom`, each `{style: thin|medium|thick|dashed|dotted|double|hair,
    color?}`), `align` (`h`: left, center, right, center_across, `v`: top, middle, bottom, `wrap`, `indent`,
    `rotation`: degrees or `stacked` for vertical text, `shrink`, `rtl`: right-to-left reading order). `link`
    (`{url}` or `{sheet, cell}`) and `comment` (text of a note).
  - Workbook: `names` (`{name, ref}` defined names, `ref` like `=Notes!$B$1`).
  - `features`: what the case needs, as plain names (`cell-font`, `table`, `print-titles`, ...). A writer that
    lacks one exits 3 for the whole case, which is reported as unsupported.
  - `informational`: the file checks (package, schema, Office, `asserts`) still decide, but a mismatch between
    `expect` and what Fetlar reads does not fail the case. Used where `expect` is what Excel itself shows and
    Fetlar's reader falls short (`xlsx-number-formats-locale`).
- **docx**: `blocks` (heading, paragraph, list_item, table, image, toc, page_break) or `sections` with page
  setup, plus `styles`, `lists`, `defaults`, `headers`, `footers`, `properties`. Runs carry character formatting,
  links, fields, notes and comments. The expected reading is derived from the blocks; `read_as` overrides it
  where Word's reading differs (a note mark reads as `[^1]`, a field as its result), `read_also` lists the tables
  nested in a table (the reader lists them after it).
  - Top level: `rtl` (the sections are right to left), `properties` (`title`, `author`, `subject`, `keywords`,
    `comments`, `category`, `company`, `language`, `created`, `custom` as name to text, number or boolean),
    `defaults` (`font`, `cs_font`, `size`, `lang`, `bidi_lang`, `rtl`, `space_after`, `line_spacing`), `styles`
    (`id`, `name`, `type` paragraph, character or table, `based_on`, `next`, `link`, run and paragraph keys; table
    styles take `borders`, `first_row`, `band_rows`), `lists` (named definitions for `num_format`: `{"legal":
    {"legal": true}}`), `headers` and `footers` (`default`, `first`, `even`, each text, a list of runs or
    `{"blocks": [...]}`).
  - Block: `heading` (`level`), `paragraph`, `list_item` (`ordered`, `level`, `num_format`, `list`), `table`
    (`rows`, `header_rows`, `repeat_header`, `header_shading`, `borders`, `widths`, `merges`, `cell_align`, `rtl`,
    `row_height`, `cell_margin`, `style`; a cell is text or an object with `text`, `runs`, `span`, `shading`,
    `valign`, `blocks`), `image` (`src`, `fallback` for SVG, `width_in`, `height_in`, `alt`, `name`), `toc`
    (`levels`, `dirty`), `page_break`. Paragraph keys: `style`, `align`, `rtl`, `space_before`, `space_after`
    (points), `line_spacing`, `line_exact`, `line_at_least`, `indent_left`, `indent_right`, `indent_first`,
    `indent_hanging` (inches), `keep_with_next`, `keep_together`, `page_break_before`, `widow_control`,
    `outline_level`, `border`, `shading`, `tabs`, `bookmark`. Run keys: `text`, `bold`, `italic`, `underline`,
    `strike`, `double_strike`, `color`, `highlight`, `size`, `font`, `cs_font`, `superscript`, `subscript`,
    `small_caps`, `all_caps`, `hidden`, `spacing`, `shading`, `lang`, `rtl`, `style`, `link`, `footnote`,
    `endnote`, `comment`, `field`, `tab`, `break`, `symbol`, `bookmark`.
  - Section: `page`, `orientation`, `margins`, `columns`, `start`, `rtl`, `rtl_gutter`, `page_number_format`,
    `page_number_start`, `line_numbers`, `vertical_align`, `title_page`, `page_borders`, `headers`, `footers`,
    `blocks`.
- **csv**: `rows`; `excel_shows` when Excel changes values on opening (leading zeros); `informational` cases
  report rather than fail.
- `asserts`: `{part, xpath, min, max, about}`; `part` may be a glob; `binary` checks a part exists. In an xlsx,
  `sheet` (a sheet name) replaces `part` and checks that sheet's part; `sheet` with `cell` (`B3`) runs the xpath
  on a `<resolved>` element made from that cell's style, holding copies of its `xf` (with the alignment), `font`,
  `fill`, `border` and a `numFmt` with `numFmtId` and `formatCode`, so an assert such as
  `//s:font[s:b and s:color[substring(@rgb,3)='FF0000']]` follows the cell's style index and holds whatever
  numbers a writer or Excel gives the styles. Excel rewrites number formats when it saves (`yyyy-mm-dd` becomes
  `yyyy\-mm\-dd`, `h:mm AM/PM` becomes built-in 18, `[$-ar-SA]` becomes `[$-401]`): `formatCode` is normalised
  (backslashes removed, built-ins spelled out, `[$-ar-SA]` as `[$-401]`), so write the assert with the plain
  format. Excel drops no feature in these cases; `xlsx-*` asserts hold in both the file and Excel's copy.
- `LONG_TEXT_<n>` stands for n characters of mixed Latin and Arabic text.

Known Fetlar reader gaps, kept visible in `xlsx-number-formats-locale`: fractions (`# ?/4` reads as `4 ?/4`,
`# ??/??` shows the raw number), Arabic month and day names (`[$-401]`), the Hijri calendar (`B2` prefix is printed
literally, `[$-1060401]` is read as Gregorian) and Arabic-Indic digits (`[$-2000401]`). A trailing `_)` pad is
trimmed (`1,234.50 ` shows as `1,234.50`).

## Feature catalog

The target is every feature people use in Word and Excel, Arabic and right to left included. ✅ has a case;
⬜ is planned.

### Word

| Area | Features | |
|---|---|---|
| Text | bold, italic, underline, strike, color, highlight, size, font, superscript, subscript, small caps | ✅ |
| Text | underline styles and colors, double strike, all caps, hidden, character spacing, run shading, complex-script bold, size and font, language | ✅ |
| Text | run borders, shadow, emboss, engrave, text outline, kerning, East Asian layout (the library has most of these; no case yet) | ⬜ |
| Paragraphs | alignment, spacing before/after, line spacing, indents (left, first line, hanging), keep with next, page break before | ✅ |
| Paragraphs | tabs and tab leaders, borders, shading, widow control, keep lines together, outline level, exact and at-least line spacing, distribute and kashida alignment | ✅ |
| Styles | custom paragraph and character styles based on others | ✅ |
| Styles | table styles with header and banded rows, linked styles, next style, document defaults (fonts per script, size, language, right to left) | ✅ |
| Styles | theme fonts and colors, latent styles, style sets | ⬜ |
| Lists | numbered and bulleted, levels | ✅ |
| Lists | custom formats, restart, legal numbering (1.1.1), multilevel definitions, Arabic letters, bullets inside numbering | ✅ |
| Lists | picture bullets, list styles linked to heading styles | ⬜ |
| Arabic / RTL | right-to-left paragraphs, runs, sections and tables; Arabic language and complex-script fonts; mixed Arabic and Latin | ✅ |
| Arabic / RTL | Arabic list numbering (letters; `hindiNumbers` is written as Word does, but Word for Mac renders it with Devanagari digits and LibreOffice as 1 2 3, so ١ ٢ ٣ cannot be guaranteed) | ✅ |
| Arabic / RTL | `hindiNumbers` page numbers (same caveat), kashida justification, right gutter, Arabic defaults | ✅ |
| Arabic / RTL | Hijri dates in fields (the library writes any field instruction; no case) | ⬜ |
| Sections | page size, orientation, margins, columns, several sections | ✅ |
| Sections | line numbering, page borders, vertical alignment, section start types, columns with a separator, page number format and start | ✅ |
| Headers / footers | default and first-page, PAGE and NUMPAGES fields | ✅ |
| Headers / footers | odd/even pages, pictures in headers, per-section headers, linked to previous | ✅ |
| Tables | header row repeated and shaded, merged across and down, column widths, borders, cell alignment | ✅ |
| Tables | nested tables, row height, cell margins, vertical alignment, fixed and automatic layout, right-to-left with merged header | ✅ |
| Tables | text direction in cells, floating tables | ⬜ |
| Pictures | inline picture with alternative text and size | ✅ |
| Pictures | SVG with PNG fallback, pictures in headers | ✅ |
| Pictures | floating pictures with wrapping, shapes, text boxes | ⬜ |
| References | hyperlinks (external and to bookmarks), bookmarks, footnotes, endnotes, table of contents field | ✅ |
| References | captions with SEQ fields, cross-references (REF, PAGEREF), generic fields | ✅ |
| References | index, citations, table of contents built from the headings (the TOC field is written; Word fills it on update) | ⬜ |
| Document | title, author, subject, keywords | ✅ |
| Document | custom properties, comments with author and initials | ✅ |
| Document | tracked changes, content controls (forms), watermarks, protection, templates | ⬜ |
| Robustness | XML special characters, control characters, emoji, astral-plane characters, line breaks, tabs | ✅ |

### Excel

| Area | Features | |
|---|---|---|
| Cells | numbers, text, dates, booleans, formulas with stored results, number formats | ✅ |
| Sheets | several sheets, Arabic names, right to left, merged cells, frozen panes, column widths | ✅ |
| Robustness | XML special characters, control characters, text that looks like a formula or number, long text | ✅ |
| Formatting | fonts (bold, italic, underline, strike, size, color, name), fills, borders, alignment, wrap, indent, rotation, shrink, center across, row heights | ✅ |
| Formatting | named cell styles, theme colors, gradient and pattern fills, rich text inside a cell, diagonal borders | ⬜ |
| Data | tables (ListObjects), autofilter, hyperlinks (external, internal), data validation (list, whole number), conditional formatting (cell value, color scale), comments | ✅ |
| Data | other validation types, data bars and icon sets, formula and top/bottom rules, threaded comments, table totals row, slicers, pivot tables | ⬜ |
| Layout | print area and titles, headers/footers, orientation, paper, fit to width, margins, page breaks, grouping and outlines, hidden rows and columns, frozen panes (rows, columns, both) | ✅ |
| Layout | sheet tab colors, hidden sheets, zoom, split panes, different first-page header, scaling percent | ⬜ |
| Numbers | currencies (SAR, AED, USD, euro), percent, thousands and scaling, negatives in red or parentheses, scientific, leading zeros, text, dates and times, elapsed time | ✅ |
| Numbers | fractions, Arabic month names, Hijri calendar, Arabic-Indic digits (cases exist; Fetlar's reader does not show them as Excel does yet) | ✅ |
| Arabic / RTL | right-to-left sheet, Arabic headers and sheet names with spaces, reading order, right alignment, mixed Arabic and Latin | ✅ |
| Objects | defined names | ✅ |
| Objects | charts, pictures, sheet and workbook protection | ⬜ |

### CSV

| Area | Features | |
|---|---|---|
| Encoding | UTF-8 with byte order mark so Excel reads Arabic | ✅ |
| Quoting | commas, quotes and line breaks inside fields | ✅ |
| Excel's conversions | leading zeros and long numbers (reported) | ✅ |
| Options | delimiter, line endings (CRLF or LF), UTF-16 LE, formula-injection guard (plain numbers like -3 are left alone) | ✅ |
| Options | other encodings (UTF-16 BE, legacy code pages), a `sep=` line, quote-all mode | ⬜ |

## Template filling (`fetlar fill`)

Cases with `"kind": "fill"` hold a `template` (the input of `fetlar write`, so the templates are made by Fetlar's
own writer, never taken from third parties), the `data`, and what the result must read as (`blocks` for Word,
`expect` for Excel, plus `asserts`). `check.py` makes the template, fills it with `fetlar fill --today 2026-03-01`
and judges the file like any other: validator, Office opens it without repair, content from the file and from
Office's copy, XPath assertions on both. Excel results that need calculating (`expect_raw` for the file
itself, `expect` for Office's copy, which has the formulas' results). `generate` builds the big ones (1,000
rows, 1,000 letters); a mail merge also reads every letter and checks its own record.

```sh
uv run tools/writer-check/check.py --only fill            # with Word and Excel
uv run tools/writer-check/check.py --only fill --no-office
uv run tools/writer-check/bench.py --fill [--scale 0.1]   # Fetlar, docxtpl, docxtemplater: speed and memory
uv run tools/writer-check/fill_probe.py                   # the same small templates through the three tools
```

`bench.py --fill` and `fill_probe.py` need `docxtpl` (`uv` installs it) and, for docxtemplater (open-source core
only, no paid modules), `npm install` in `bench-adapters/node`.
