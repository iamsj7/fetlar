# Changelog

## Unreleased

### Fixed
- Excel templates and edits: a formula copied to other cells now moves its whole-column references too (`=SUM(A:A)` one column right becomes `=SUM(B:B)`), as whole-row references already did. Reading was already right.

## 0.7.2 (2026-12-04)

PowerPoint reads the slide numbers, dates and footers a slide shows, and the benchmark scores PowerPoint against PowerPoint's own rendering.

### Reading
- PowerPoint reads the page furniture a slide shows: its footer, date and slide number, and the slide numbers in text boxes on its layout or master. A slide-number field shows the slide's number, not the text the file stores. Slide numbers and dates are on by default; `--no-slide-numbers` (MCP `slide_numbers: false`, `Options::slide_numbers = false`) leaves them out, and footers are always read. `--slide-numbers` is no longer needed and is still accepted. This changes the default output of decks that show numbers, dates or footers.

### Benchmark
- PowerPoint is scored against Microsoft PowerPoint's own PDF of each deck plus its speaker notes (LibreOffice's PDF has no notes and draws equations as pictures). On the 30 decks: Fetlar 98.6% / 99.5%, MarkItDown 92.6% / 98.8%, Docling 83.5% / 99.8% (1 deck failed), pandoc 81.4% / 87.3%. All 112 files: Fetlar 95.9% / 96.5%. See docs/bench/methodology.md.

### Fixed
- Windows: saving searches from two programs at once could fail with "Access is denied" while the other was releasing its lock; it now waits, as for a held lock.

## 0.7.1 (2026-12-04)

The tag v0.7.0 was never released: its Linux builds stopped on a timing test that was too strict for slow build machines. Everything it held ships here, with that test's limit raised.

Fetlar reads diagrams, formulas and PowerPoint comments, edits a file in place, and uses much less memory. The minor version moves (0.7, not 0.6.1) because the library type `CellMark` changed (see Library).

### Reading
- Diagrams are read by default. Flowcharts and connector diagrams in PowerPoint, Word and Excel, and SmartArt, come out as numbered steps with links (`2. Check against PO → 3`, decisions marked `◇`, swimlanes in `⟨…⟩`), and org charts as a nested list. A link the file states (a connector glued to two shapes) is exact; a line that only sits next to a shape is read by position and marked `≈`; a line that cannot be tied to two shapes is counted in the JSON (`unresolved`) and never guessed. `--diagrams strict` keeps only links the file states or that touch, `--diagrams all` also keeps links found by position when unsure, and `--no-diagrams` gives the scattered text as before. Charts say what they are in JSON (`chart.chart_type`, stacking, axis titles, invisible helper series), and a Gantt chart is read as tasks with start, end and duration. On 86 hand-labelled pages, 99.6% of the links Fetlar reports are right and 87.9% of the labelled links are found; most of those pages were generated, so real-world slides score lower. This changes the default output of files that hold diagrams; `--no-diagrams` restores the old text.
- New `--formulas` (MCP `read_office_file`: `formulas: true`). Excel cells show their formula after the value, `3 ⟨=SUM(A1:B1)⟩`, and JSON gets a `formulas` list on each table (shared formulas expanded, array formulas in braces, cells with a formula but no saved value listed too). Old `.xls` formulas are not read. Formula size and count are capped, and a cap that is hit gives a warning.
- `--marks` for PowerPoint: comments with author, date and replies (old and modern comment parts), the text and fill colours of shapes (theme colours resolved through the slide, layout and master, with tint, shade and the other colour modifiers), highlights, bold and italic, the animation build order (`Animation order: 1. …; 2. … (with previous)`), and video and audio clips.
- `--marks` for Word: watermarks (`[watermark: DRAFT]`, text or picture), and text boxes that exist only as old VML drawings are read.
- `--marks` for Excel: a dropdown whose list is on another sheet or in a defined name now shows its options (the first 100, and how many more).
- Markdown and text output put one caption line before each chart with its type, title and axis titles. This is a deliberate change to the default output for files that hold charts.

### Writing
- No change to the writers.

### Editing
- New `fetlar edit FILE ...`: change one thing in a real document and leave the rest as it was. Word (`.docx`, `.docm`): replace text, insert a paragraph or a table row, delete a paragraph, add a comment, accept or reject tracked changes. Excel (`.xlsx`, `.xlsm`): set a cell's value or formula, keeping its style. PowerPoint (`.pptx`, `.pptm`): replace text in slides, tables and speaker notes. Word edits are tracked changes with an author and a date unless `--no-track`. Untouched parts are copied byte for byte, the edits are all-or-nothing (exit code 65 and nothing written when one cannot apply), `--expect N` checks the number of matches, `--dry-run` writes nothing, and a digitally signed file is refused without `--force`. The output is written to a temporary file and renamed. `--edits FILE.json` takes a list of edits. The report lists each edit and what `fetlar diff` finds between old and new.
- New MCP tool `edit_office_file`, the same edits, writing a new file inside the allowed folders; Word edits are tracked changes by "AI (Fetlar)" unless told otherwise.
- Macro files: the command line edits `.docm`, `.xlsm` and `.pptm` and warns that the macros are kept unchanged and not checked; the MCP tool refuses them, so an agent does not rewrite a macro file without a person deciding.

### Compare
- `fetlar diff --report OUT.docx --lang ar` writes the comparison report in Arabic, right to left. English output is unchanged.
- Whole-column and whole-row references (`A:A`, `1:1`) in shared formulas now shift as Excel shifts them, so a copied formula is no longer reported as changed.
- Comparing workbooks goes sheet by sheet and skips sheets that are identical.

### Search and index
- A search hit in an old `.xls` file names the exact cell (`Budget!C14`), as `.xlsx` does.
- The index reads a workbook sheet by sheet instead of holding the whole workbook and its text. Files are admitted by an estimate of their peak memory, 512 MB together by default; big files wait for room, and a file bigger than the budget runs alone. `fetlar index add|update|rebuild|watch --memory-mb MB` or `FETLAR_INDEX_MEMORY_MB` changes the budget (also used by `index exclude` and the MCP tool `index_add_folder`). Search results are unchanged.

### MCP
- Continuation pages of a long result are served from a private cache, so the second and later parts do not read the file again. The cache lives in a private temporary folder of the user (permissions 0700 and 0600), is keyed by the file's path, size, times and the options, is checked against the file on every call, holds at most 512 MB, and is removed when the server ends. Unix only; on Windows the behaviour is as before.
- `read_office_file` takes `formulas` and `diagrams` (`on`, `strict`, `all`, `off`); `edit_office_file` is new (see Editing).

### Speed and memory
All figures were measured on an Apple Silicon Mac with release builds, best of several runs, and the output was byte-identical before and after unless a section above says otherwise.
- Indexing 112 files: peak memory 923–993 MB → 611–642 MB and 2.20 s → 1.80 s, from reading workbooks sheet by sheet and admitting files by the memory budget (measured on top of the allocator change below).
- Allocator: mimalloc 3 instead of 2. Indexing the same 112 files peaked at about 1.44 GB before and 0.98 GB after, and the largest single read at 282 MB → 249 MB, at the same speed.
- Reading a large workbook with `--marks` (1.43 million cell marks): 1585 MB → 513 MB in Markdown, and 1.81 s → 1.32 s. The cell mark went from 184 to 32 bytes.
- Comparing two large workbooks (the largest pair in the test set): 1.49 s → 0.13 s and 533 MB → 95 MB.
- Editing a large workbook (`--set`): 0.93 s → 0.54 s and 379 MB → 248 MB.
- A Word file with a 23.8 MB body: 177 MB → 64 MB, and slightly faster, by reading the body in pieces.
- Large Excel reads: one workbook 360 MB → 260 MB and 0.84 s → 0.70 s, by streaming each sheet's XML from the zip and freeing it once its cells are read.
- MCP: asking for the next part of a long read, 1.36 s → 0.003 s (median). The first call of a cut result is 1 to 4% slower, because it writes the cache (20 to 30 ms).
- JSON, Markdown and text are written to the output as they are produced, which lowers the peak by 160 to 200 MB on the largest workbooks in JSON.

### Library (breaking)
- `CellMark` stores its colours as `Rgb` (fill and font colour) and keeps its rare fields in `CellMore`, behind accessor methods, instead of public fields. New exports: `Rgb`, `RgbHex`, `CellMore`. This is why the minor version moves. `Options` gained `formulas` and `diagrams`, `RenderOptions` gained `formulas`, and `Block` gained `formulas`, `diagram` and `chart`.

### Fixed
- Word: a text edit inside a text box also reaches its fallback copy, and accept and reject handle section, table, row, cell and numbering changes and moved ranges.
- Excel dropdowns, formulas and Word watermarks are bounded by limits, so a crafted file cannot make a read slow or large.
- `fetlar edit` refuses a Word or PowerPoint part nested deeper than 256 levels, the reader's limit, with a clear error and the file untouched; deeply nested crafted files no longer crash it or make it slow.
- Comparing or editing a workbook whose cells are stored out of order is as fast as in order (a crafted 200,000-row sheet: 33 s before, 0.13 s after).
- Edits never write characters that XML cannot hold, so the edited file always opens; Excel edits keep attribute prefixes; text hidden by a character style is not matched by a Word replace; the edit size limit covers the whole call.
- The MCP edit tool recognises a macro file by its content (VBA parts, content types, relationships), not only by its name, and refuses a file it cannot check.
- Word watermark text leaves out hidden runs.

## 0.6.0 (2026-12-03)

Fetlar is open source again.

- License: Fetlar is licensed under the Apache License, Version 2.0 (LICENSE, NOTICE), for everyone, businesses included. Versions 0.5.0 to 0.5.6 stay under the Fetlar License Agreement they were released with. `--help` and `--version` say so. The name and logo are trademarks (TRADEMARKS.md).
- New: CONTRIBUTING.md (contributions under Apache-2.0 with a Developer Certificate of Origin sign-off), CODE_OF_CONDUCT.md, issue and pull request templates.
- Fixed: `fetlar update` did not build on Windows (zip 9 returns entry names as a `Result`).
- Rust 1.91 or newer is needed to build (notify-types 2.3); the fuzz lockfile is current again.
- Fixed: on Windows, a folder path in the `\\?\` form with `..` in it is refused by `index_add_folder` and `fetlar index`, and is resolved before the allowed-folder check of `write_office_file` and `fill_office_template`.
- Fixed: `index_add_folder` under a tight `FETLAR_MCP_MAX_MEMORY_MB` says to raise it instead of showing a bare system error.
- No change to reading, writing or any output.

## 0.5.6 (2026-12-01)

The tag v0.5.5 was never released; everything it held ships here, with the fixes below.

Reading what formatting means, and writing more of what business documents need. From an audit after a user asked an AI about "the blue highlighted points" in a Word file.

### Reading
- `--marks` is hardened against crafted files: values from the file are escaped in HTML tables and the `-t html` preview, rendering many overlapping marks stays fast, and conditional formatting has a work limit (rules left out are listed as not applied).
- New `--marks` (MCP `read_office_file` and `describe_office_file`: `marks: true`). It shows what colour and annotation carry: Word highlights, text colour, shading, bold and italic; cell fills and font colours in Word tables and Excel (theme and indexed colours resolved, with a colour name such as red, amber or light blue); Word comments with the text they cover, Excel notes and threaded comments; tracked insertions and deletions with author and date; the conditional formatting that applies to a cell; the options of an Excel dropdown; picture alt text; link targets; equations as readable text (`E=mc^2`). Markdown uses `<mark>`, `<span>`, `<ins>` and `<del>` and `[fill:FF0000 red]` cell markers; JSON gets `marks`, `cell_marks` and `comments`. `describe_office_file` with marks counts them per page. Without `--marks` the output is as before, except for the two changes below.
- Legacy Word form check boxes now show ☑ or ☐ (some tables gain a column that used to be empty), and content-control check boxes without a glyph show their state.
- Charts drawn on Excel sheets are read as data tables with their title.

### Word writing
- Fixed: top-level `"rtl": true` made only the section right to left; paragraphs, headings, lists and tables now are too, as documented. A block can opt out with `"rtl": false`.
- Fixed: pictures given as `data:` URIs work from the command line. A picture URL says it is not fetched and suggests a file or a data URI.
- New: numbered headings, `"heading_numbers": "1.1"` (also `chapter`, `A.`, `I.`, `I.A.1`, `arabic-indic`, `abjad`), as real Word numbering linked to Heading 1 to 9, shown in the table of contents and read back by Fetlar. `"numbered": false` leaves a heading out.
- New: `watermark` (text, per document or per section) and `text_box` blocks (callouts and floating boxes).
- Keys a block does not honour (`num_format`, `ordered`, `list`, `level` on a heading or paragraph) exit with code 3 instead of being ignored. Refusals of unsupported blocks (chart, shape, equation, ...) point to a workaround.
- `fetlar write --format docx` and `--format xlsx` start with the most used keys.

### Markdown input
- Footnotes, HTML tables (with `colspan` and `rowspan`), heading ids `{#id}` and links within the document. Anything it cannot keep (picture URLs, pictures or tables in cells, other raw HTML, links to files, undefined footnotes) gives a warning on stderr or in the MCP reply instead of being dropped silently. `--style` takes `heading_numbers` and `watermark`.

### Excel writing
- Fixed: the command line now refuses the formulas the format description says it refuses (IMAGE, WEBSERVICE, INDIRECT, CELL and others, other workbooks, unknown sheets or tables) and unsafe links, defined names and list sources, with exit code 65. Before, only the MCP tool did.
- New: automatic column widths (`"width": "auto"` per column, `"auto_width": true` per sheet), measured from the text as Excel shows it, with flat memory on large sheets.
- New: pictures (`images`) and charts (`charts`: bar, column, line, pie, scatter, area; stacked, percent, axis titles) on sheets, from the command line and over MCP, with limits on their number and size.

## 0.5.4 (2026-11-30)

Word writing, from a real report of building a branded Word file with 0.5.3.

- Fixed: a run with `text` and a `break`, `tab` or `symbol` lost its text without a warning (`{"text": "FIRST", "break": "line"}` wrote only the break). The text is written first, then the symbol, tab and break. The MCP `write_office_file` tool had the same bug.
- Keys that would be ignored now exit with code 3 instead of being dropped: a field run with `symbol`, `tab` or `break`; `result`, `name`, `format` or `instruction` without `field`; `tooltip` without `link`; `comment_author` or `comment_initials` without `comment`; `start` anywhere but an ordered list item. A run with `field` and `text` shows the text as the field's result. A table cell with both `text` and `runs` exits 65. The cell key `v_merge`, which was accepted but never used, now exits 3: use `merges`.
- Fixed: a cell's `shading` was written on the cell, its paragraph and its text. It is now written on the cell only, so cell padding and later restyling in Word work. A cell's own `shading` also wins over the table's `header_shading`.
- New: Markdown input. `fetlar write report.md -o report.docx` writes a Word file from Markdown: headings, paragraphs, bold, italic, strikethrough, code, links, pictures, ordered, nested and task lists with real numbers, pipe tables with alignment (columns sized to their text), quotes, rules and Arabic or right-to-left text. `--markdown` reads Markdown from stdin, `--style brand.json` adds fonts, styles, headers, footers, page setup, table defaults and embedded fonts, and front matter `title:` sets the document title. MCP `write_office_file` takes `markdown` and `style` in place of `content`.
- New: `fetlar write --format docx|xlsx|csv|tsv|template|all` prints the input format, the same text as MCP `describe_write_format`. The docx format now lists every key the writer accepts, including cell `color`, border `style`/`width`/`color`/`space`, tab stops `pos`/`kind`/`leader`, and what `break` does (`line`, `page`, `column`, after the run's text).
- New: `fetlar write` prints one line on stderr when it succeeds (`fetlar: wrote report.docx (48 KB): 70 blocks, 6 tables, 2 images`); `-q` leaves it out. `--verify` reads the file back and prints it as Markdown.
- New: paragraph `border` can be set per side (`top`, `bottom`, `left`, `right`, `between`; `start` and `end` as aliases), also in headers and footers, for a rule under a header or above a footer.
- New table keys: `header_color`, `band_shading` (one colour, or `[odd, even]`), `cell_padding` and `font_size`; `header_bold` is on by default for header rows. A cell's own settings win. `"widths": "auto"` sizes columns to their text within the page width.
- New: `"embed_fonts": ["fonts/Brand-Bold.ttf"]` embeds TrueType fonts in the Word file (obfuscated `word/fonts/*.odttf`, as Word does), so brand fonts show on machines that do not have them. Fonts whose license forbids embedding are refused; preview-and-print-only and variable fonts give a warning. A font the document names that is neither embedded nor installed on this machine gives a warning (stderr, or listed in the MCP reply). Library: `DocxOptions::embed_font`, `EmbeddedFont`.
- `fetlar mcp` keeps working after `fetlar update` replaces the program: a session keeps running the version it started with, and the first reply after an update says a restart picks up the new one. The "Fetlar was updated while this server was running" error is gone. The kept copy of the program lives in a private temporary folder and is removed when the server ends, also when it is stopped with SIGTERM, SIGINT or SIGHUP; folders left by a killed server are removed by the next server after an hour. If the kept copy is deleted or cannot run (a `noexec` temporary folder), the server starts the installed program instead.
- A mistyped command gets a hint: `fetlar describe-format docx` says to use `fetlar write --format docx`, MCP tool names point to their commands, and near misses get "Did you mean …".

## 0.5.3 (2026-11-29)

- New `fetlar update`: updates the program to the latest version (or `--version X.Y.Z`, 0.5.3 or newer, which is the first public and signed release; an older one than you have needs `--force`). It downloads the build for your system from fetlar.dev, checks size and SHA-256 against `latest.json` and `SHA256SUMS`, runs the new program once to confirm its version, then replaces the running one (Windows: the old file is renamed to `.old` and removed on the next run). Any failure leaves the current program untouched; a folder you cannot write to gets the install command instead, never sudo. `fetlar update --check` only reports (exit 0 up to date, 10 update available, 1 error). Fetlar never checks for updates by itself: the network is used only when you run `fetlar update`, never by the MCP server. `FETLAR_DL_BASE` overrides the download address (https only, or http on localhost). Releases are signed: `fetlar update` downloads `SHA256SUMS.sig` (a minisign signature, legacy Ed25519 format, made offline with `scripts/sign-release.sh`) and verifies it, and its trusted comment `fetlar <version>`, against the public key built into the program before it reads the checksum list; without a valid signature nothing is installed. Public key `RWRxNSKFydwfQgglI2+/8tk7KUu9AAOHy8ZKHOtiqZEuTW90hL4R1blO`. After an update the running `fetlar mcp` server asks for a restart instead of starting the new program. The new program's setuid/setgid/sticky bits are never kept. Adds `ureq` (rustls with the system's certificate store, no OpenSSL), `sha2`, `flate2`, `ring` and `base64` to the command-line program.
- `fetlar diff`: text and Markdown output end with a summary line ("12 changes: 5 edited, 3 added, 2 removed, 2 moved") for every pair that compares (Word, Excel, .xls, CSV, TSV). Identical files still print nothing. JSON keeps its fields and gains a `summary` object with the counts. New `DiffReport::counts()` and `summary()` in the library.
- `fetlar diff`: a paragraph that stays in the same order while its heading is edited and ends up on the other side of it (so it now sits in another section) is reported as moved; it was missed before.
- `--highlight-xlsx`: workbooks that write SpreadsheetML with a prefix (`<x:sheetData>`, `<x:row>`, as the OpenXML SDK does) are patched in place instead of being written anew. A part that mixes prefixes still falls back to the rebuilt copy.
- `--report`: the date in the Word report is the local date on Windows too (it was UTC there).
- Search: results come in the same order every time. Files of equal score are ordered by path, and the places shown for a file by score and then by their position in the file (sheet, slide or section order). This covers the CLI, MCP `search_office_files` and the library.
- Markdown: a paragraph line made only of dashes (`---`, `- - -`) and a lone list marker (`-`, `1.`, `2)`) are escaped, so they no longer become a rule, a setext heading underline or an empty list item.
- `fetlar diff`: an empty heading no longer starts a new section for move detection.
- Markdown: a line that starts with an Arabic-Indic digit (`٣.`) is no longer escaped; only ASCII digits start a Markdown ordered list.
- Tests for search cell addresses with identical (and hidden) duplicate rows.

## 0.5.2 (2026-11-29)

- Markdown headings are no longer escaped as if they could start a list or quote: a heading "1. Delivery" comes out as `## 1. Delivery`, not `## \1. Delivery`. Only a trailing run of `#` (which Markdown would drop as a closing sequence) is escaped, as in `## Item \#`. Paragraphs and list items keep their line-start escapes.

## 0.5.1 (2026-11-29)

- Output size: in the default Markdown mode, a table with merged cells now comes out as an HTML table (with `colspan` and `rowspan`) instead of a pipe table, so the Markdown for such files is larger. `--md-tables pipe` gives the old pipe tables.
- Merged cells are real now. The table model carries them: `Block::spans` (a list of `fetlar::Span { row, col, rowspan, colspan }`, the top-left cell of each merge; covered cells stay empty strings in `rows`, so code that ignores spans reads what it read before; `model::table_with_spans` builds a table with them). They are read from the file: `<mergeCells>` (.xlsx), `MERGEDCELLS` (.xls), `gridSpan` and `vMerge` (Word), `gridSpan`, `rowSpan`, `hMerge` and `vMerge` (PowerPoint tables) and `colspan` and `rowspan` (HTML).
- Markdown: in `--md-tables auto`, a table that has merged cells is written as an HTML table with real `colspan` and `rowspan` and a `<thead>` for its header rows, like right-to-left tables already were (line breaks stay `<br>`). `--md-tables pipe` still forces pipe tables (the text in the first cell of the merge, blanks after it) and `html` always writes HTML. Tables without merged cells give the same pipe tables as before. The HTML preview (`-t html`) uses the spans too; plain text is unchanged.
- JSON: a table with merged cells has `spans`, a list of `{"row", "col", "rowspan", "colspan"}` (0-based, only for merges of more than one cell). Tables without merges have no `spans` key, so their JSON is unchanged.
- Export: `-t docx` writes merged cells as `gridSpan` and `vMerge` (a merge that crosses the 63-column split starts again in the next table) and `-t xlsx` as `mergeCells`; Fetlar reads its own export back with the same spans.
- Spreadsheet header rows: a table whose first row has merged group labels (Electric Power Monthly style: "Generation at Utility Scale Facilities" over twelve columns) takes the label rows under it as header rows too, up to the first section row, so the whole header is in `<thead>`; a merged label that reaches below the header makes those rows header rows, in every format. Header rows are no longer cut short at the first column label row.
- Empty cells are empty: a cell that holds only a line break or spaces (Excel keeps those) is written as an empty cell in pipe and HTML tables, not as `<br>`. JSON keeps the cell text as it was.
- License: Fetlar is now proprietary software under the Fetlar License Agreement (LICENSE): free for personal use and a 30-day evaluation by an organization; any other use needs a commercial license (hello@fetlar.dev). The crates are no longer published (`publish = false`). `--help` and `--version` point to https://fetlar.dev.

## 0.5.0 (2026-11-29)

- Fixes after review: a highlighted copy of an .xlsm/.xltx/.xltm is a plain workbook (macro parts and macro or template content types dropped); the highlight patch refuses XML it could break (single quotes, odd spacing, comments, CDATA, more than 64,000 styles) and writes the copy anew instead; comparing with an .xls, CSV or TSV ignores formulas (they are not stored there); a search hit keeps its `place` (block, row, column) in the read sheet; an index made by a newer Fetlar is refused and left alone (only an older one is rebuilt); the launchd schedule retries and keeps the old agent on failure; the Windows task is made from XML and catches up missed runs (`StartWhenAvailable`); saved searches skip bad entries and lock while saving; an MCP `index_add_folder` call stops with margin before the call limit and keeps what it read.
- Search: a spreadsheet hit names the cell, `Budget!C14`, with how many other cells of that sheet match too (text
  output `[Budget!C14, 2 more cells]`, JSON `cell`). New public `fetlar::cells::read_cells` gives every non-empty cell
  of a workbook with its address. The index format is now 3: an older index is rebuilt when it is updated and is
  refused, with the way out, when searched.
- Saved searches: `fetlar search --save NAME QUERY`, `--saved NAME`, `--list-saved`, `--delete-saved NAME`, kept in
  `saved-searches.json` in the index folder (library: `fetlar_index::saved`), so the app and the command line share them.
- Nightly update, off by default: `fetlar index schedule on --at 02:30 | off | status` installs a per-user launchd
  agent (macOS), Task Scheduler task (Windows) or systemd user timer (Linux; a crontab line to paste where there is
  none). Library: `fetlar_index::schedule`.
- MCP `index_add_folder` adds a folder to the index only inside a folder the person allowed:
  `fetlar index mcp-allow PATH | --list | --remove PATH` (`[mcp] allowed_roots`). Links that lead outside, `..`, system
  folders, the whole home folder and the index itself are refused.
- `fetlar index watch` keeps the index current while you work: changes are noticed by the operating system (the `notify` crate), coalesced after a quiet moment and applied with
  the ordinary update, so searching is never held up.
- Export to Word and Excel. `fetlar IN -t docx|xlsx -o OUT` (library: `fetlar::write::docx::from_document`,
  `write_document`, `Document::to_docx`; `fetlar::write::xlsx::from_document`, `Document::to_xlsx`) writes what was read
  as a Word file with real headings, lists (bullets, numbers, letters, Roman numerals, Arabic letters and digits,
  `1.1.1`, carried-on numbering), tables (header row, number columns, right-to-left), links, headers and footers, and
  Arabic and right-to-left text; or as a workbook. Deterministic. Not carried by the model, so not exported: fonts,
  colors, merged cells, pictures and footnote anchors.
- `fetlar diff OLD NEW` (library: `fetlar::diff`) compares two Word files or two Excel workbooks as people see
  them: changed paragraphs with the changed words, table cells, headers, footers, footnotes and moved
  paragraphs; cells by displayed value and formula, rows inserted or deleted without shifting the rows below,
  sheets added, removed, renamed or hidden. Text, Markdown or JSON output; exit `0` identical, `1` different,
  `2` error. PowerPoint and HTML are refused with a clear message.
- `fetlar diff` also compares CSV and TSV files (any encoding the reader handles, Arabic included) and old `.xls`
  files, cell by cell through the same grid as Excel: `.xls` with `.xls` or `.xlsx`, CSV or TSV with CSV or TSV.
  A pair that does not compare (a CSV with a workbook, text that is not a table) now says which pairs do, instead
  of "Not a valid Office file (bad zip)". New `diff_bytes_as` takes the file formats when known.
- `fetlar diff OLD NEW --highlight-xlsx OUT.xlsx` (library `fetlar::diff::highlight_paths`, `highlight_bytes_as`)
  writes a copy of the new workbook with changed cells blue, added rows green and a "Changes" sheet that lists
  every change, deleted rows included. An `.xlsx` is patched in place, so values, formulas, formats, widths,
  merges and charts are untouched; an `.xls`, CSV or TSV is written anew from its values (no formats or widths).
- `fetlar diff OLD NEW --report OUT.docx` (library `DiffReport::to_docx`) writes the comparison as a Word report:
  title, both file names and the date, counts, then each change under its heading or sheet with old words struck
  through, new words bold and moved items noted; Arabic and right-to-left text in right-to-left paragraphs.
- MCP: new `compare_office_files` tool (`old_path`, `new_path`, `formatting`, `hidden`, `max_changes`, `offset`) that
  returns a summary and the JSON of `fetlar diff -f json`, with the same time and memory limits as the read tools.
- Local search. New crate `fetlar-index` (Tantivy, so `fetlar` itself stays small and keeps building for wasm) and the
  commands `fetlar index add|remove|list|update|status|skipped|exclude|forget|rebuild` and `fetlar search QUERY
  [--type T] [--limit N] [--json]`. One index document per Word section (nearest heading), sheet, slide or
  CSV table, so a result says where it matched and shows the matching line with the words marked. The analyzer
  runs at index and query time and folds Arabic spelling: alef variants, `ة`/`ه`, `ى`/`ي`, diacritics, tatweel,
  Arabic-Indic and Extended digits to ASCII, light prefix and suffix stripping (only when three letters remain),
  Latin lowercased; stored text keeps the original. The index lives in the user data folder (`0700` on Unix;
  `--index-dir` or `FETLAR_INDEX_DIR` to change), with a JSON catalog of file times, sizes and content hashes for
  incremental updates and `fetlar-index.toml` for folders, types and excludes (defaults: `~$*`, `.git`,
  `node_modules`, temp files). Files are read in parallel with the reader's limits; damaged, password-protected,
  oversized, timed-out and unsupported files go to `fetlar index skipped` and never stop a run; hidden sheets and
  text are not indexed unless `--hidden`. MCP gains `search_office_files` and `index_status`. Watching folders,
  scheduling and cell addresses for spreadsheet hits are not part of this release. A folder is an index only if it
  carries a `.fetlar-index` marker (a non-empty folder without one is refused, never changed); raised limits and
  `--hidden` retry the files they affect; an interrupted update leaves no duplicates.
- Reads CSV, TSV and HTML into the same document model as the Office formats, so every output, `fetlar mcp` and
  the WebAssembly build work unchanged. CSV/TSV: delimiter sniffing (`,` `;` tab `|`), quoted fields with line
  breaks, ragged rows, UTF-8 (with or without BOM), UTF-16 with BOM and Windows-1256/1252 for other bytes,
  numeric columns right-aligned in Markdown, cell and column limits. HTML (html5gum tokenizer): headings,
  paragraphs, nested ordered and unordered lists, tables with `colspan` and `rowspan`, links, `<pre>`, `<br>`,
  `dir`/`lang` direction; script, style, navigation and hidden content dropped. New: `InputFormat`,
  `read_bytes_as`; `DocKind` gains `Csv`, `Tsv` and `Html`; `Block` gains `right_cols`. `read_path` and the CLI use
  the file extension; `read_bytes` detects by content and still refuses non-Office data it cannot read as text.
  Fuzz targets `csv` and `html` added.
- Reads old Excel workbooks (`.xls`, Excel 97-2003, BIFF8) instead of refusing them. The OLE container is
  opened with the `cfb` crate (MIT) and the BIFF records are parsed in `xls.rs` into the same pages and
  tables as `.xlsx`, so every output format, the MCP server and the web build work unchanged: shared strings
  (including strings split across CONTINUE records, rich text and phonetic runs), numbers (RK, MULRK),
  text, booleans and errors, formulas as their cached result, number formats through the same code as
  `.xlsx` (separators, decimals, percentages, dates in the 1900 and 1904 systems, Hijri and Arabic locales),
  hidden sheets, rows and columns (left out unless `hidden`), right-to-left sheets. A password-protected
  `.xls` is refused like a protected `.xlsx`. `.doc` and `.ppt` are still refused, now with a message that
  says they are not supported yet; Excel 5/95 workbooks (BIFF5) are refused too. The result has kind `xlsx`.

## 0.3.0 (2026-11-27)

Writing Office files. `fetlar write` makes CSV, TSV, Excel (.xlsx) and Word (.docx) files from JSON, streaming,
with Arabic and right-to-left support; `fetlar fill` fills Word and Excel templates (mail merge with `--each`);
`fetlar mcp` gains `write_office_file`, `describe_write_format` and `fill_office_template` for AI clients, confined
to allowed folders and screened for formulas, fields and links that run code or reach outside the file. The
reader shows Excel number formats as Excel does, including Arabic locales, Hijri (Kuwaiti and Umm al-Qura)
calendars and Arabic-Indic digits. Acceptance checks with Microsoft Word and Excel and benchmarks against the
other writers are in `tools/writer-check` (`RESULTS.md`).

Breaking for library users: `Error::Io` is `Io { kind, message }`; `Cell` gained variants and is no longer `Eq`;
`ParaFormat::numbering` takes a `ListInstance`. See the entries below.

- MCP: `fill_office_template` fills a `.docx`, `.dotx`, `.xlsx` or `.xltx` template with `{{placeholders}}`
  from JSON `data` (`template`, `data`, `path`, `overwrite`, `missing`; one output per call, so a mail merge
  calls it once per record). It returns the output path, the size, structured warnings (kind, location,
  message) and a read-back. `describe_write_format` takes `kind: "template"` and describes the syntax, with
  Arabic examples that the tests fill. Safety for a model that may be prompt-injected and a template that may be
  hostile: templates are read only from `FETLAR_MCP_TEMPLATE_ROOTS` (default: the write folders) without
  following links, as a regular file with one name, with the four extensions and within
  `FETLAR_MCP_MAX_TEMPLATE_MB` (25), macro-enabled files refused; the output follows the rules of
  `write_office_file` and has the template's kind; `strip_external` is always on; pictures only as checked
  `data:` URIs; limits `FETLAR_MCP_FILL_MAX_ITERATIONS` (1,000,000), `FETLAR_MCP_FILL_MAX_OUTPUT_MB` (100) and
  200,000 characters per value; missing values are listed all at once with their places in the template.
  `tools/writer-check/mcp_fill_e2e.py` drives it with a real MCP client and the Open XML validator.
- Template filling, security review fixes (hostile templates and a prompt-injected model; each repro of the
  review is a test in `crates/fetlar/tests/template_security.rs`):
  - The package is parsed, never text-matched. Fields are read with a streaming XML parser (all `w:instrText`
    of a field joined, entities decoded, whitespace/quotes/backslashes/zero-width characters ignored, `w:instr`
    read as an attribute, `DDE`/`DDEAUTO`/`INCLUDETEXT`/`INCLUDEPICTURE`/`INCLUDE`/`LINK`/`IMPORT`/`DATABASE`/
    `MACROBUTTON` refused, a field whose kind a nested field computes refused) in every XML part of the package.
  - Every part named `*.rels` in any case is parsed; relationships are checked against an allowlist of types
    that are internal and safe in Word and Excel files (documented in `template/external.rs`); the only
    external relationship kept is a hyperlink to `http`, `https` or `mailto`. `oleObject`, `package`,
    `aFChunk` (altChunk), `subDocument`, `externalLink`, `connections`, `queryTable`, ActiveX, `mailMergeSource`,
    macro projects, web add-ins, ribbons and every unknown type are refused; with `strip_external` the attached
    template (relationship and `w:attachedTemplate`), digital signatures, the ribbon (`customUI`) and web add-in
    task panes are removed instead. Relative targets that leave the package, look like addresses or use
    backslashes are refused.
  - The main part is the one `_rels/.rels` names (`officeDocument`), exactly one, `/word/document.xml` or
    `/xl/workbook.xml`; anything else is refused.
  - Parts that no relationship leads to are left out of the output (and their content type entries) when
    `strip_external` is on; OLE compound files under non-picture names, UTF-16 XML parts, and
    parts of embedded objects, connections or external links are findings; `w:updateFields` and `w:dirty` are
    removed (reported when external references are kept).
  - `[Content_Types].xml` is parsed: `vbaProject`, `vbaData`, `activeX` and `macroEnabled` are refused anywhere
    (any case, entities decoded, any extension), also as a relationship type or a part name.
  - Zip entry names with `..`, a leading `/`, a backslash, a drive letter or control characters, and names that
    differ only in case, are refused.
  - New `FillOptions::screen_formulas` (`FormulaScreen`): every formula of an Excel template (cells, shared and
    array formulas, defined names, data validations, conditional formats, table formulas) goes through the
    caller's check before anything is written; the MCP tool uses the formula check of `write_office_file`.
    `fullCalcOnLoad` is still set, but only after the formulas passed.
  - New `FillOptions::max_uncompressed_mb` (default 512; MCP `FETLAR_MCP_FILL_MAX_UNCOMPRESSED_MB`, default 256)
    caps the bytes written before compression, all parts together; hitting it is `Error::TooLarge`.
  - `ImageAccess::max_pixels`, `max_pictures` and `max_total_bytes` are enforced where the picture is resolved,
    so `{{%logo | trim}}`, `join` and `default` cannot get around the MCP pre-check.
- Template filling, review fixes (each has a test; the Excel and Word ones were checked in Excel and Word):
  - Excel: a loop inside `{{?x}}` no longer moves the rows below twice; loops nest with correct per-group
    ranges (subtotals, grand totals); references into rows a false `{{?x}}` deleted become `#REF!` and ranges
    are clipped; relative references in repeated rows follow Excel's fill-down rule (running balances work),
    `$` rows never move; array formulas get a range per copy; table column names follow placeholder headers;
    a loop past the last row is an error (exit 75); notes, threaded comments and their drawing anchors move with
    their rows (first copy only inside a repeated row); pictures keep their size; `x14` ranges (sparklines,
    2010 data bars, validations) move; `_xHHHH_` in a value stays literal; chart caches of moved ranges are
    dropped; errors name the template cell; rich text keeps the placeholder run's formatting.
  - Word: footnotes and endnotes in a loop get a note per copy; an Arabic value gets its own run, the literal
    text keeps its properties, `w:b w:val="0"` is not treated as bold; filling a filled file again picks unused
    media names and ids; numbers print at 15 digits like Excel; `.dotx`/`.xltx`/`.docm` without macros fill into
    ordinary documents, macro-enabled content types are refused.
  - Safety: a limit on placeholders, elements and compiled bytes for the whole template (manyhdr-style files
    fail fast); row and anchor numbers read from a template are bounded and arithmetic on them is checked;
    `FillOptions::strip_external`, `FillReport`, `Template::fill_report` and structured `Warning`s for
    placeholders left in unfilled places and for external references.
  - `fetlar fill`: warnings on stderr, `--strip-external`, `--overwrite`; `--each a.b` removes only the list;
    stops at the first failure; names compared after NFC and case folding, invisible format characters
    removed; existing files are never replaced without `--overwrite`; a failed move is rolled back; picture
    files with several hard links are refused.

- MCP write hardening after review: only `.csv`, `.tsv`, `.xlsx` and `.docx` names (no dot-files, no build or
  package file names); on Unix the output folder is held open and reached from the allowed root with
  `O_NOFOLLOW` at each step, the temporary file is created in it with `O_EXCL | O_NOFOLLOW` and put in place
  with a no-replace rename (`renameatx_np`, `renameat2`, or `link`), so links planted while a call runs cannot
  redirect a write; formulas refuse any whitespace but a plain space and any non-letter non-ASCII character
  outside quotes, sheet prefixes must name a sheet of the workbook, HYPERLINK needs one literal first
  argument; pictures are read without following links, must be PNG, JPEG, GIF or BMP (no SVG) within 100
  megapixels, at most 1,000 different ones, and are copied into the scratch folder once each; the watchdog
  starts at the top of a write and the server removes a killed child's scratch folders; paths outside the
  allowed folders get one message that does not reveal where they lead; an empty or relative
  `FETLAR_MCP_WRITE_ROOTS` allows nothing.
- Excel writer: formulas with an unclosed string, quoted sheet name, bracket, parenthesis or brace are refused as
  invalid, and future functions are no longer prefixed inside table parts (`a[SORT(1)]`). MCP: table references
  need a table defined in the content and hold only column names and table items.
- MCP: `write_office_file` and `describe_write_format`, so AI clients can write .csv, .tsv, .xlsx and .docx
  files (Arabic and right-to-left included). The tool takes the same JSON as `fetlar write` and returns the
  absolute path, the size and a read-back by Fetlar's reader. Safety for input from a model that may be
  prompt-injected: files are written only under `FETLAR_MCP_WRITE_ROOTS` (default: the working directory)
  with symbolic links and `..` resolved first, never through a symbolic link, never over a special file,
  never over an existing file without `overwrite: true`, and only with the extension of the kind; Word files
  are always written in safe mode; CSV cells starting with = + - @ are guarded unless
  the guard is always on for calls (only the server setting `FETLAR_MCP_CSV_GUARD=off` disables it) and delimiters are limited to `,` `;` `|` space and tab; Excel formulas are tokenized and allowed only if every function computes from values
  (an allow-list; IMAGE, WEBSERVICE, INDIRECT, CELL, DDE and external workbooks are refused), defined names,
  validation sources and print areas take plain references only, and links other than http, https and mailto are refused; pictures are base64 data or
  files under the allowed folders, never URLs. Caps: `FETLAR_MCP_MAX_INPUT_MB` (50),
  `FETLAR_MCP_MAX_PICTURE_MB` (20), `FETLAR_MCP_MAX_TEXT_CHARS` (1,000,000), 32,767 characters per Excel
  cell. Each write runs in the per-call child process with the time limit, and a watchdog stops it and
  removes its temporary files at the limit. Errors name the path to the bad value and list the valid keys.
  `fetlar mcp --help` lists the tools and settings. The writer's own errors for an unknown key in xlsx and
  docx now list the valid keys.
- Templates: `fetlar fill TEMPLATE DATA.json -o OUT` and `fetlar::template` (`fill_docx`, `fill_xlsx`, `Template`)
  fill Word and Excel files with `{{placeholders}}` from JSON: values with formatters (Excel number formats,
  dates, Hijri dates, Arabic-Indic digits), loops over table rows, paragraphs and Excel rows (everything below
  moves and every reference follows), conditionals, pictures in Word, `--each` for a mail merge, `--missing`
  and `--today`. Placeholders split by Word over runs are found; right-to-left values get complex-script run
  properties; repeated content gets unique ids; untouched parts are copied compressed byte for byte; data is
  escaped and can never become markup, a placeholder or a formula; pictures are read only from what the caller
  allows (no link is followed). Compile time is linear and capped. See the README ("Filling templates").
- Word writer, review fixes (each with a test, Word-verified where it concerns Word). Relationship ids no longer
  collide when two or more notes or comments hold links or pictures (Word refused those files). Docx and xlsx
  write no ZIP64 entries by default (pandoc could not open any docx); `large_file` (`--large-file`) opts in,
  and a part over 4 GB is a clear error otherwise (xlsx: please check in Excel). A footnote or endnote can be
  referenced once; no note references or comments in headers, footers or comments; bookmark names are unique
  across body, notes and comments (case-insensitive). A failed paragraph takes back its links, pictures and
  bookmarks, a failed part its bookmark names; table of contents entries are checked before anything is
  written. Long custom number properties are written with an exponent (1e22 and up). A section that gives
  only a default header or footer also uses it on even pages. Negative space before and after, first-line
  and hanging indents are refused. Styles: `basedOn` cycles, wrong kinds (`pStyle`, `rStyle`, `tblStyle`,
  `basedOn`, `next`, `link`), duplicate names (case-insensitive, built-in names on another id) and a second
  default of a kind are errors; replacing Normal keeps `w:default`. Continued vertical merges need a merged
  cell above with the same span and stay empty. `ParaFormat::numbering` takes the `ListInstance` that
  `list_instance` returns and is checked against the writer's lists. Notes and comments are no longer capped
  with parts (800 headers and footers; 100,000 notes or comments). Pictures without a size use their DPI (PNG
  pHYs, JPEG JFIF and EXIF, BMP) and shrink to the section's text width (a 4032 x 3024 photo works);
  `decorative` pictures are marked; the TOC tab stop and default table columns follow the section's text
  width; a byte order mark is not right-to-left text.
- `hindiNumbers` (Word's "Hindi Arabic" list and page number format): measured in Word for Mac, it shows
  Devanagari digits (१ २ ३) whatever language, direction or font the file says, and LibreOffice shows 1 2 3.
  Word itself writes `hindiNumbers` for that style, so the writer does the same; the README and catalog now
  say the digit script is Word's choice.
- `fetlar write` docx: the table of contents lists the document's headings (cached entries with `_Toc`
  bookmarks and `PAGEREF` page numbers from a best-guess page count) and is dirty by default, so Word rebuilds
  it; `--safe` and `DocxOptions::safe()` for untrusted input (allow-listed fields, `http`, `https` and `mailto`
  links only); `--large-file`; a symbol code above 0xFFFF is an error; a lone surrogate escape in the JSON
  gets its own message; help says memory is about the size of the JSON input. `DESIGN.md` in the writer
  folder notes how templates and an MCP tool would fit.
- Fuzz target `docx_write` builds headers, notes and comments with links and pictures and checks unique
  relationship ids, declared ids, balanced fields, single note references and unique bookmark names.
- Word writer. `fetlar write case.json -o out.docx` writes a document from JSON blocks (`{"kind": "docx",
  "blocks": [{"type": "heading" | "paragraph" | "list_item" | "table" | "image" | "toc" | "page_break", ...}]}`, or
  `"sections"` with page setup; see `fetlar write --help`). Blocks are streamed, so memory stays flat. The output
  opens in Word without repair, passes Microsoft's Open XML validator with no errors, and Word's own re-saved
  copy reads back identically (23 cases in `tools/writer-check`). Unknown keys exit 3, wrong types and duplicate
  keys exit 65, the output is written atomically.
- Library: `fetlar::write::docx::DocxWriter` (also `fetlar::write::DocxWriter`), a streaming Word writer. Runs:
  bold, italic, underline styles and colors, strike, double strike, color, highlight, shading, borders, size, fonts
  per script (Latin, complex script, East Asian), caps, small caps, hidden, character spacing and scale, super and
  subscript, language, right-to-left runs, tabs, line, page and column breaks, symbols, fields (PAGE, NUMPAGES,
  DATE, SEQ, REF, PAGEREF, TOC, any instruction) with cached results, footnotes, endnotes, comments, hyperlinks
  (external and to bookmarks), bookmarks, inline pictures (PNG, JPEG, GIF, BMP, SVG with a PNG fallback, size and
  alternative text). Paragraphs: styles, every alignment (justify, distribute, Arabic kashida, start and end),
  right-to-left, indents, spacing, line spacing, keep rules, widow control, outline level, borders, shading, tab
  stops with leaders, numbering. Lists: bullets, numbers, multilevel, legal (1.1.1), Arabic letters and Arabic-Indic
  digits, restarts. Tables: grid widths, spans and vertical merges, header rows, borders, shading, cell margins,
  vertical alignment, row heights, right-to-left tables, fixed layout, nested tables, table styles with conditional
  formats. Sections: paper sizes, orientation, margins and gutter (right gutter for right-to-left), columns, break
  types, right-to-left sections, page number format (Arabic-Indic) and start, line numbers, page borders, vertical
  alignment, headers and footers per section (default, first, even, inherited when not given). Styles: document
  defaults (Arabic-friendly: complex-script font, `ar-SA`), 40 built-in styles, your own paragraph, character,
  table and numbering styles, linked and based on others. Notes and comments with their separators, core, app and
  custom document properties. Styles the content uses (or that styles refer to) must exist: an undefined one is an error at
  `finish`, because Word would quietly use Normal. Only the last paragraph of the body is held back (so a section break can attach to
  it); pictures are kept until `finish`.
- Word writer measurements: 20,000 paragraphs (half Arabic, bold runs, a 20 x 5 table every 200 paragraphs):
  0.01 s, 3.8 MB peak, 0.15 MB file (`docx-rs` 0.07 s, 159 MB, 5.3 MB; `python-docx` 6.8 s, 82 MB, 0.16 MB).
- Writer-check: eight more docx cases, a recursive `src` fix for pictures, headers and footers per section,
  `read_as` for note marks, `read_also` for nested tables; the python-docx adapter reports what it cannot do.
- Excel writer. `fetlar write case.json -o out.xlsx` writes a workbook from JSON sheets (`{"kind": "xlsx",
  "sheets": [{"name", "rtl", "cols", "merges", "freeze", "autofilter", "rows": [[{"v", "t", "fmt", "f",
  "style": {...}}]]}]}`; see `fetlar write --help`). Rows are streamed, so memory stays flat. The output opens in
  Excel without repair and passes Microsoft's Open XML validator. Options `--shared-strings` and
  `--compression 0-9`. A key the writer does not know exits with code 3 and leaves no file.
- Library: `fetlar::write::xlsx::XlsxWriter` (re-exported from `fetlar::write`), a streaming workbook writer: sheets
  one after another straight into the zip, no temp files. Text cells (inline strings by default, or a shared string
  table with `StringMode::Shared`), numbers (as spelled or shortest round-trip), booleans, dates (Excel serial
  numbers in the 1900 system with its 1900-02-29 quirk, or 1904), formulas with a stored result. Styles with
  number formats, fonts, fills, borders, alignment (wrap, indent, rotation, reading order) and named styles, all
  deduplicated. Sheets: right-to-left, column widths, row heights, hidden and outlined rows and columns, merges,
  frozen panes, filters, tables, hyperlinks, comments, data validation, conditional formats, print setup,
  defined names, tab colors, hidden sheets, document properties. Sheet names are checked as Excel does, text is
  escaped (`_xHHHH_` for control characters), the 32,767 character, row and column limits are enforced, and cells
  out of order are an error. 300,000 rows x 6 columns: 0.22 s, 3 MB peak, 10.5 MB (`rust_xlsxwriter` constant
  memory: 0.65 s, 3.8 MB, 10.4 MB).
- XLSX writer checks that Excel's own repair would otherwise catch (the validator passes these files, Excel
  refuses them): a table's header cells must be text equal to its column names (add the table before its header
  row; numbers are refused), no merge or sheet filter over a table, no `TRUE`/`FALSE` or cell-like names, at
  most 206 custom number formats (measured with Excel for Mac; automatic date formats count), names that Excel
  folds to the same text (`Straße`, `STRASSE`) are duplicates. Formulas get `_xlfn.` for functions newer than
  Excel 2007 (`XLOOKUP`, `TEXTJOIN`, `IFS`, ...; `XlsxOptions::future_functions`), `_xHHHH_` escapes inside
  formulas, error results (`Cached::Error`), subnormal numbers are stored as 0, links are percent-encoded,
  comment shape ids no longer collide past 1,023 comments, `merge` reports overlaps at once. Style ids belong to
  the writer that made them. Rows and columns are 0-based throughout the library; `Range` replaces the 4-tuple.
- `fetlar write` xlsx: unknown keys inside tables, validations, conditional formats, print and styles exit 3,
  duplicate JSON keys and wrongly typed values exit 65, text conditions are quoted correctly, `-o -` writes
  nothing when the input turns out bad, and an interrupt or SIGTERM removes the temporary file.
- Library: `Cell` has `Int`, `Float`, `DateTime` and `Formula` and is no longer `Eq`; `fetlar::write::DateTime`.
  `CsvWriter` writes them too (dates as ISO text, a formula as its stored value).

Breaking for library users: `Error::Io` is now `Io { kind, message }` (it carries the `std::io::ErrorKind`).

- `fetlar write INPUT.json -o OUT.csv`: write a CSV from JSON (`{"kind": "csv", "rows": [...]}`). UTF-8 with a
  byte order mark and CRLF by default, so Excel opens Arabic correctly. Options: `--delimiter`, `--no-bom`,
  `--lf`, `--encoding utf-16le`, `--guard-formulas`. A file
  named `write` in the current folder is still read as before, with a hint on stderr; `fetlar -- write` and
  `fetlar ./write` always read it. Output goes to a temporary file and is renamed when complete, so a failed write
  leaves no partial file and keeps an old one. Rows are streamed (1M rows x 6 columns: 765 MB -> 112 MB peak).
  Kind `tsv` and `--encoding utf-16le` default to tab. A closed pipe on `-o -` ends quietly. With
  `--guard-formulas`, fields holding `,`, `;` or tab are quoted too; this protects spreadsheet programs that
  parse CSV quoting, not tools that split without honouring quotes.
- `fetlar write` refuses input without `rows`, with two `rows`, or in UTF-16; a UTF-8 byte order mark in the JSON
  is skipped. Invalid options (a letter, control character or, with the guard, `'` as delimiter) exit with code
  2 before anything is created. Output is flushed to disk before the rename, a dangling symlink is written
  through, and a replaced file keeps its permission bits (also a read-only one: it is replaced). With `write` as
  a file in the current folder, `fetlar write in.json -o out.csv` still writes.
- Library: `fetlar::write::Cell` (text, number as spelled, boolean, empty) and `CsvWriter::write_cells`;
  `CsvOptions::validate`; `CsvWriter::abandon`. `CsvWriter` and `CsvOptions` are re-exported from
  `fetlar::write`.
- Library: `fetlar::write::csv` (`CsvWriter`, `CsvOptions` with builder setters), a buffered streaming writer
  (`flush`, `finish`; dropping flushes best effort, but not after a failed write). Quotes a field only
  when needed. 1,000,000 rows in 0.31 s, 2.2 MB peak (the `csv` crate: 0.32 s, 2.1 MB).

Excel number formats, checked against Microsoft Excel (about 11,000 value and format pairs in
`crates/fetlar/tests/fixtures/numfmt_excel*.tsv`).

- Fractions: `# ?/4`, `# ?/?`, `# ??/??`, `?/?`, `0 0/0` and the like. Fixed denominators round to the
  nearest n/d; `?` placeholders take Excel's approximation (the last continued-fraction convergent that
  fits, which is not always the nearest fraction), with Excel's spacing. Before, they read as General.
- Arabic locales: `[$-401]`, `[$-ar-SA]` and the other Arabic ids give Arabic day and month names and
  ص / م for AM/PM (Iraq, Syria, Jordan and Lebanon use كانون الثاني, شباط, ...). A locale in one section
  applies to all of them.
- Hijri calendar: the `B2` prefix and `[$-1060401]` (calendar 6). Excel uses the Kuwaiti algorithm, a
  tabular calendar (leap years 2, 5, 7, 10, 13, 15, 18, 21, 24, 26, 29 of a 30-year cycle), not Umm al-Qura:
  matched on every day from 1900 to 2118. Hijri month names for `mmm`/`mmmm`, in Arabic or (with an English
  locale) Excel's transliteration.
- Digit systems: `[$-2000401]` and the other `[$-NN...]` digit prefixes write Arabic-Indic, Persian,
  Devanagari, ... digits in numbers, dates and fractions (literal text in quotes is left alone).
- Dates: 1900-02-29 (serial 60) and day 0 read as Excel shows them; weekdays of serials below 61 follow Excel;
  `y`, `yyy`, `ddddd`, `mmmmmm` and the like; `a/p` keeps its case; time rounds the way Excel does.
- Fractional seconds: `hh:mm:ss.000`, `[ss].00`, `mm:ss.0`, with the carry into seconds and minutes.
- Rounding: ties round away from zero on the 15 significant digits Excel keeps (2.675 with 2 decimals is
  2.68, 0.5 is 1, -2.5 is -3), also in scientific format. Before, binary ties went to the even digit.
- A negative number that shows only zeros has no minus sign (`-0.001` with `0.00` is `0.00`); the accounting
  zero (`_(* "-"??_)`) reads `-`, not `-0`; numbers at or below 2.2250738585072014E-308 are 0.
- Hijri calendar, more: Umm al-Qura (`[$-1170000]B2dd/mm/yyyy`, calendar 0x17, used by a Saudi GASTAT file) follows
  Excel's own month-length table from 1318 to 1450 AH (serials 121 to 47251) and the Kuwaiti algorithm outside it,
  matched on every serial from 1 to 79,999. Hijri dates work in 1904 workbooks, and the `B1` (Gregorian) prefix is
  read.
- General follows Excel: at most 11 characters (the minus sign not counted); the exact value when it fits, else
  rounded to fit from 0.0001 up to 99,999,999,999, else scientific with up to 6 digits (`7.9E+11`, `1.41801E-12`).
  Before, 12-digit whole numbers were written in full and small numbers had four digits.
- Numbers are read on 15 significant digits with ties at the 16th digit going toward zero
  (1234567890123455 is 1234567890123450).
- Conditions (`[>100]`, `[>=1000]`, `[<0]`, `[=0]`, `[<>50]`) choose the section as Excel does: first match wins;
  sections without a condition take what is left (above zero, below zero, the rest); a single conditional section
  shows General for other numbers; a number no section takes shows `####`; the matched section of a condition
  that only negative numbers meet shows the number without its minus sign.
- Digit patterns with literal text between the placeholders (`000-00-0000`, `# ### ##0.0`, `(000) 000-0000`,
  `#,##0 "x" 0`): the digits fill the placeholders from the right with the text where it is, extra digits join the
  leftmost placeholder, thousands separators every three digits, `0.#` shows `5.`, `#,###` shows nothing for 0.
  Engineering notation (`##0.0E+0`) uses exponents that are a multiple of the integer placeholders; `E-00` has no
  plus sign. `@` and `@" x"` show a number as General.
- Dates Excel cannot show read `####`: negative serials and serials past 31 December 9999 (1900 system), serials
  past 2957003 (1904). Negative 1904 serials show a minus sign and the date of the absolute value. Excel fills the
  column width with `#`; a file does not say it, so Fetlar writes four.
- Empty sections (`0;;"z"`, `;;;`) show nothing; `[$-F800]` and `[$-F400]` (also `x-sysdate`, `x-systime`) show the
  long date and the time in Excel for Mac's US English format ("Wednesday, November 1, 2023", "12:00:00 AM").
- Fractions: the numerator Excel can show is limited (`?/4` up to 32767/4, `?/?` below 2,147,483,647 without a whole
  part); beyond it `####`. With Arabic digits the lone zero of `# ?/?` stays `0`.
- Conditions: a negative number that fails a first condition `[>0]`, `[>=0]`, `[>-1]`, `[<-1]` (an inequality with a
  threshold of zero or below) loses its minus sign in the catch-all second section and in the General fallback;
  a conditional number section followed only by a text section (`[>100]0;@`) shows `####` for other numbers.
- Fractions of 1e15 and more show their whole part (`# ?/?` on 1e15), `####` without one; fixed denominators of
  more than five digits (an invalid format in Excel) read as General. A percent that overflows is `####`.
  Charts in 1904 workbooks use the 1904 date system.
- Format codes longer than 255 characters read as General, as in Excel, and every width is clamped: hostile
  codes (65,536 zeros) cannot panic or allocate without limit.
- `numfmt::format_number` keeps the padding of `_)`, `_(` and `?` placeholders as Excel shows it; cell text in
  the reader is trimmed as before.

## 0.2.0 (2026-11-25)

Breaking for library users: `Options` has new fields (`deadline`, `parallel`, `slide_numbers`, `hidden`), `Error` has a `Timeout` variant
and is now `#[non_exhaustive]`.

- Faster, with the same output byte for byte (checked on 1,164 real-world files in seven option sets).
  One process per file on an Apple Silicon Mac, release builds: 112 mixed files 4.2 s -> 1.7 s, 27 large
  Arabic Word contracts 375 -> 218 ms, 80 GASTAT workbooks 971 -> 410 ms, 11 Oman bulletins 1,062 -> 572 ms.
  - The main part of a document is parsed once (Word files: a third faster).
  - Markdown and text are written into one buffer, without copies of tables and pages.
  - The CLI uses mimalloc. Inflate uses zlib-rs only (miniz_oxide and zopfli are no longer built).
  - Large workbooks (256 KB or more of sheet XML) are read a sheet per thread: 1.5-2.5x faster on big
    workbooks, with more peak memory. `Options::parallel` and the default `parallel` feature control it.
  - Release binaries are built with profile-guided optimisation (`scripts/pgo-build.sh`).
- Peak memory on a 328 MB sheet: 1.35 GB -> 0.9 GB.
- Several inputs or folders in one run: `fetlar <INPUT>... -o FOLDER`, one output file per input, on all
  cores. Exit code: `0`, or the code of the first input that failed; failures are reported on stderr.
- `FETLAR_THREADS=N` caps the threads (`1`: one file and one sheet at a time).
- Paths and errors printed to stderr have control characters escaped.
- `fetlar mcp`: a Model Context Protocol server with `describe_office_file` and `read_office_file`, for
  Claude, Codex, Cursor and other agents.
- `fetlar mcp` runs each tool call in a child process with a time limit (`FETLAR_MCP_TIMEOUT_SECS`, default
  60) and, on Unix, a memory limit (`FETLAR_MCP_MAX_MEMORY_MB`, default 4096). A file that crashes or stalls
  the reader returns an error result; the server keeps serving.
- `--timeout SECS` gives up on a slow file with exit code `75`. The library has `Options::deadline` and
  `Error::Timeout` for the same.
- The library no longer uses `unwrap`, `expect` or unchecked indexing, and clippy lints keep it that way.
- A Claude skill in `skills/fetlar`.
- `--slide-numbers` (`Options::slide_numbers`, MCP `slide_numbers`) includes PowerPoint slide numbers: the
  slide's own number box, number fields in text boxes on the layout or master, and the layout's or master's
  number placeholder when the header and footer settings switch it on.
- `--hidden` (`Options::hidden`, MCP `hidden`) includes hidden slides, hidden sheets, rows and columns, and
  hidden text in Word.
- Equations: runs next to each other are joined, so a word Office split where its formatting changes stays
  whole ("Money", not "Mon ey"). Separate parts of a formula are still spaced ("π r 2").
- A text box on the slide master with a slide-number field no longer prints the field code (`‹#›`).
- MCP: asking for pages that do not exist lists the pages the file has.
- Excel: characters stored as `_xHHHH_` escapes are decoded (`bell_x0007_char` read as `bellchar`, `_x005F_x0041_`
  as the literal text `_x0041_`, emoji written as surrogate pairs as one character); invisible control
  characters are dropped.
- Credit line in `--help` and `--version`.
- Licence, advisory, duplicate-crate and source checks with cargo-deny (`deny.toml`), run in CI.
- Weekly RustSec advisory check (`.github/workflows/audit.yml`) with cargo-deny and cargo-audit.
- Dependabot: weekly grouped Cargo updates and GitHub Actions updates.
- Minimum supported Rust version 1.89 (`rust-version`), tested in CI; `rust-toolchain.toml` with rustfmt and clippy.
- Releases include a CycloneDX SBOM (`fetlar-<version>-sbom.cdx.json`).
- Releases carry GitHub build provenance attestations for the archives and SBOM, where the plan allows.
- `THIRD-PARTY-NOTICES.txt` with every bundled crate's licence, shipped in release archives and checked in CI.
- `cargo semver-checks` in CI for the `fetlar` library against the latest release tag.
- GitHub Actions pinned to major versions with read-only default permissions.
- Continuous fuzzing: cargo-fuzz targets in `fuzz/` for the readers, imported HTML, number formats and
  normalization, run nightly in CI.

## 0.1.0

First release, under the Apache-2.0 licence.

- Word, Excel and PowerPoint (`.docx .xlsx .pptx` and their macro and template variants) to Markdown,
  plain text or JSON.
- Word: the document's own list numbering, merged and nested tables, footnotes and endnotes, headers and
  footers, text boxes, content controls, tracked insertions, hyperlinks, equations, symbol fonts.
- Excel: values as Excel displays them (number, date, percent and custom formats), tables split at blank
  rows, header rows rejoined across a blank row, hidden sheets, rows and columns left out.
- PowerPoint: reading order, grouped shapes, SmartArt, tables, charts as data, equations, speaker notes
  (`--no-notes` to leave them out).
- Right-to-left text and Arabic list numbering; `--normalize llm|search` for language models and search
  indexes.
- Safe on untrusted files: no DTDs or entity expansion, limits on zip size, parts, cells, slides and
  nesting, recovery of damaged zips. Workbooks over the cell limit are cut off with a note.
- Exit codes `65`, `66`, `74` and `75` for unreadable files, unreadable input, unwritable output and
  files over a safety limit.
