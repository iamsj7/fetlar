# Writer benchmark results

Office and CSV writers compared on the same workloads, across ecosystems. Fetlar's writer is the subject; every
other number is a library run through the same harness.

- Machine: Apple Silicon Mac (Apple M5), macOS 27.3 (Darwin 27.3.0), 24 GB RAM. Date: 2026-11-26.
- Speed and memory: median of 3 cold process runs each (`/usr/bin/time -l`: wall seconds, peak resident MB). Java and
  .NET runs include runtime start-up and JIT warm-up, like every other row.
- A writer only gets a time when its output is read back and every value checks out (xlsx and docx with the Fetlar
  build in this worktree, csv with Python's csv module). "Readable: yes" means that check passed.
- The machine was not idle: another agent was driving Excel during part of the run, so treat differences under
  about 10 percent as noise.
- Accuracy is the no-Office pass only: package check, Open XML SDK validator, Fetlar read-back, feature asserts. The
  Microsoft Office open and re-save pass is still to run.

## Commands

```sh
export PATH="$(dirname $(rustup which cargo)):/opt/homebrew/bin:$PATH" JAVA_HOME=/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home
export DOTNET_ROOT=~/.dotnet GOFLAGS=-mod=mod
cargo build --release                                              # target/release/fetlar
cargo build --release --manifest-path tools/writer-check/rust-bench/Cargo.toml
(cd tools/writer-check/bench-adapters/node && npm ci)
(cd tools/writer-check/bench-adapters/go && go build -o bin/writerbench . && go build -o bin/xlsxcase ./cmd/xlsxcase)
(cd tools/writer-check/bench-adapters/java && mvn -B -q package)
(cd tools/writer-check/bench-adapters/dotnet && ~/.dotnet/dotnet build -c Release -o bin/out)
(cd tools/writer-check/bench-adapters/c && make)
~/.dotnet/dotnet build -c Release -o tools/writer-check/ooxml-validate/bin/out tools/writer-check/ooxml-validate/OoxmlValidate.csproj
uv run tools/writer-check/bench.py                                 # speed, memory, size -> out/bench.json
uv run tools/writer-check/check.py --no-office --writer ...        # accuracy -> out/report.json (see below)
uv run tools/writer-check/tables.py                                # the tables in this file
```

Accuracy run (adapter commands; `NAME@kinds=COMMAND` limits a writer to those kinds):

```sh
A=tools/writer-check/bench-adapters; JCP="$A/java/target/classes:$A/java/target/lib/*"
uv run tools/writer-check/check.py --no-office \
 --writer "rust_xlsxwriter@xlsx=tools/writer-check/rust-bench/target/release/xlsxcase {case} {out}" \
 --writer "ExcelJS@xlsx=node $A/node/case-xlsx-exceljs.mjs {case} {out}" \
 --writer "excelize@xlsx=$A/go/bin/xlsxcase {case} {out}" \
 --writer "Apache POI XSSF@xlsx=$JAVA_HOME/bin/java -cp '$JCP' CaseXlsx {case} {out}" \
 --writer "ClosedXML@xlsx=$DOTNET_ROOT/dotnet $A/dotnet/bin/out/WriterBench.dll case-xlsx-closedxml {case} {out}" \
 --writer "docx (npm)@docx=node $A/node/case-docx.mjs {case} {out}" \
 --writer "Apache POI XWPF@docx=$JAVA_HOME/bin/java -cp '$JCP' CaseDocx {case} {out}" \
 --writer "fetlar@xlsx,csv=target/release/fetlar write {case} -o {out}"
```

## Speed, memory, file size

### xlsx (300,000 rows x 6 columns)

| Writer | Language | Version | Seconds | Peak MB | File MB | Readable | Note |
|---|---|---|---:|---:|---:|---|---|
| fetlar | Rust | 0.2.0 | 0.24 | 3 | 10.5 | yes |  |
| fetlar (shared strings) | Rust | 0.2.0 | 0.30 | 104 | 11.2 | yes |  |
| excelize (StreamWriter) | Go | v2.9.1 | 0.56 | 83 | 11.2 | yes |  |
| rust_xlsxwriter (constant memory) | Rust | 0.104.0 | 0.68 | 4 | 10.4 | yes |  |
| rust_xlsxwriter | Rust | 0.104.0 | 1.07 | 436 | 11.1 | yes |  |
| libxlsxwriter (constant memory) | C | 1.2.5 | 1.14 | 3 | 10.6 | yes |  |
| Open XML SDK (OpenXmlWriter, SAX) | .NET | 3.5.1 | 1.31 | 230 | 4.3 | yes |  |
| Apache POI SXSSF (streaming) | Java | 5.4.1 | 2.17 | 455 | 10.5 | yes |  |
| ExcelJS (streaming WorkbookWriter) | Node | 4.4.0 | 2.51 | 260 | 13.4 | yes |  |
| SheetJS (xlsx) | Node | 0.20.3 | 2.76 | 1231 | 27.5 | yes |  |
| ClosedXML | .NET | 0.105.0 | 3.29 | 484 | 11.4 | yes |  |
| xlsxwriter (constant memory) | Python | 3.3.4 | 3.63 | 31 | 10.6 | yes |  |
| xlsxwriter | Python | 3.3.4 | 4.30 | 414 | 11.4 | yes |  |
| polars write_excel (xlsxwriter) | Python | 2.2.0 | 5.47 | 900 | 11.5 | yes |  |
| ExcelJS (normal) | Node | 4.4.0 | 5.74 | 4417 | 11.6 | yes |  |
| Apache POI XSSF | Java | 5.4.1 | 6.05 | 3582 | 11.3 | yes |  |
| pandas to_excel (xlsxwriter engine) | Python | 3.1.1 | 8.72 | 628 | 11.7 | yes |  |
| openpyxl (write-only) | Python | 3.1.5 | 9.98 | 44 | 11.1 | yes |  |
| pandas to_excel (openpyxl engine) | Python | 3.1.1 | 11.42 | 1103 | 11.0 | yes | number/date format not as written |

### docx (20,000 paragraphs)

| Writer | Language | Version | Seconds | Peak MB | File MB | Readable | Note |
|---|---|---|---:|---:|---:|---|---|
| docx-rs | Rust | 0.4.22 | 0.07 | 158 | 5.3 | yes | headings read as plain paragraphs |
| Open XML SDK (DOM) | .NET | 3.5.1 | 0.24 | 109 | 0.1 | yes | headings read as plain paragraphs |
| docx (npm) | Node | 9.16.0 | 0.26 | 367 | 0.2 | yes |  |
| Apache POI XWPF | Java | 5.4.1 | 0.55 | 282 | 0.1 | yes | headings read as plain paragraphs |
| pandoc (Markdown input pre-generated) | Haskell (CLI) | 3.13 | 0.96 | 276 | 0.2 | yes |  |
| python-docx | Python | 1.2.0 | 6.07 | 83 | 0.2 | yes |  |
| fetlar | Rust | 0.2.0 | - | - | - | no | not built yet |

### csv (1,000,000 rows x 6 columns)

| Writer | Language | Version | Seconds | Peak MB | File MB | Readable | Note |
|---|---|---|---:|---:|---:|---|---|
| Go encoding/csv | Go | go1.27.4 | 0.32 | 15 | 92.3 | yes |  |
| fetlar | Rust | 0.2.0 | 0.33 | 2 | 93.3 | yes |  |
| rust csv | Rust | 1.4.0 | 0.34 | 2 | 92.3 | yes |  |
| duckdb COPY | Python | 2.0.1 | 0.38 | 61 | 92.3 | yes |  |
| CsvHelper | .NET | 33.1.0 | 0.49 | 60 | 93.3 | yes |  |
| polars write_csv | Python | 2.2.0 | 0.59 | 666 | 92.3 | yes |  |
| csv-stringify | Node | 6.9.0 | 0.97 | 181 | 92.3 | yes |  |
| pyarrow write_csv | Python | 26.0.1 | 1.06 | 751 | 100.3 | yes |  |
| python csv | Python | 3.12.16 (stdlib) | 1.09 | 25 | 93.3 | yes |  |
| Apache Commons CSV | Java | 1.12.0 | 1.13 | 310 | 93.3 | yes |  |
| pandas to_csv | Python | 3.1.1 | 1.68 | 785 | 92.3 | yes |  |

## Accuracy without Office


| Kind | Writer | Cases | Passed | Unsupported | Failed | Failed because |
|---|---|---:|---:|---:|---:|---|
| csv | fetlar | 2 | 2 | 0 | 0 |  |
| csv | python-csv | 2 | 2 | 0 | 0 |  |
| docx | Apache POI XWPF | 14 | 0 | 12 | 2 |  |
| docx | docx (npm) | 14 | 4 | 10 | 0 |  |
| docx | python-docx | 14 | 3 | 10 | 1 |  |
| xlsx | Apache POI XSSF | 15 | 3 | 2 | 10 | schema x5, features x3, content x3 |
| xlsx | ClosedXML | 15 | 8 | 1 | 6 | content x3, features x6 |
| xlsx | ExcelJS | 15 | 0 | 1 | 14 | schema x14, features x1, content x2 |
| xlsx | excelize | 15 | 9 | 1 | 5 | content x4, features x3 |
| xlsx | fetlar | 15 | 15 | 0 | 0 |  |
| xlsx | openpyxl | 15 | 0 | 1 | 14 | schema x12, content x4 |
| xlsx | rust_xlsxwriter | 15 | 15 | 0 | 0 |  |
| xlsx | xlsxwriter | 15 | 14 | 0 | 1 | content x1 |

Fetlar docx: not built yet (no docx writer), so it has no row in the docx speed table and no docx accuracy result.

`Unsupported` means the adapter exited 3 for the case (the library lacks the feature, or this adapter's mapping does
not cover it; both count the same) or, for the Python adapters, the adapter reported missing features. The docx npm and
POI XWPF adapters map only headings, paragraphs and runs, simple tables, page breaks and core properties (POI also
skips lists, which need hand-built numbering XML), so their `Unsupported` counts say little about the libraries.
The xlsx adapters map nearly every case key.

## What the accuracy failures are

- ExcelJS and openpyxl: the Open XML SDK validator rejects the element order inside `styles.xml` fonts in every case
  with a font. Excel is known to tolerate this; the Office pass will confirm.
- Apache POI XSSF: font child order in `styles.xml` (same validator finding), and no public API for reading order,
  header/footer codes, so those cases are unsupported. Duplicate sheet names after case folding throw.
- excelize and ClosedXML: formulas are written without a stored result, so readers and previews show nothing for
  them (`formula stores its result` fails). ClosedXML also writes frozen panes as `state="frozenSplit"`, and
  excelize needs a value for error cells that its API cannot set.
- xlsxwriter, the one failure: a formula whose result text is `_x0041_` is stored unescaped and reads back as `A`.
  Fixes applied to the xlsxwriter adapter this round: `use_future_functions`, quoted conditional-format text, and a
  default date format (the 200-formats case was reading serial numbers). `xlsx-regress-many-formats` now passes.
- Shared assert loosened: `sqref="B11:B11"` and `sqref="B11"` are the same range (ClosedXML writes the former).

## Fairness notes

- Compression levels differ and were not equalised. Fetlar uses deflate level 4; most libraries use their defaults.
  docx-rs stores its docx nearly uncompressed (5.3 MB against 0.1 to 0.2 MB for the rest).
- Open XML SDK's xlsx is about 4.3 MB against about 11 MB for the others because it writes no cell references
  (`r=`) in my SAX code; Excel reads that, but it is not the same output shape.
- SheetJS writes 27.5 MB: it does not compress this sheet as well as the others.
- Strings: some writers store text inline, others in a shared string table (Fetlar "(shared strings)" shows both
  modes); this was not equalised across libraries.
- ClosedXML sets the amount and date formats on the column; the others set them per cell. pandas `to_excel` with the
  openpyxl engine has no amount number format (its `float_format` only rounds), flagged in the Note column.
- Heading style: docx-rs, POI XWPF and Open XML SDK reference `Heading1` without defining it, so a reader sees plain
  paragraphs (flagged). python-docx, the docx npm package and pandoc ship real heading styles.
- Pandoc's Markdown input is generated before the timer; only the `pandoc` process is measured. For every Python
  library, building the data frame or rows is part of the measured time, as a user would do it.
- duckdb `COPY` writes no UTF-8 BOM (Excel opens Arabic csv wrongly without one); the others write a BOM. The csv
  `paid` column is `true`/`false` everywhere except Python's csv module (`True`/`False`); the check ignores case.
- pyarrow quotes every string in csv, which is why its file is larger.
- Java and .NET are cold processes, as asked. A long-running service would see a lower per-file time.
- Not benchmarked: Open XML SDK docx accuracy (no adapter written; the SDK is low level) and the Office pass.


## Template filling

Measured on the same laptop as the tables above, `uv run tools/writer-check/bench.py --fill --runs 5`. The same content
is built as a template in each tool's own syntax (with `fetlar write`; docxtpl needs `{%tr for %}` rows and
`{%p for %}` paragraphs, docxtemplater `{#rows}` in the first and `{/rows}` in the last cell), the same data goes in
and every output is read back with Fetlar: 50 tables of 21 rows for the report, 1,000 files with the right reference
for the letters. Each run is a cold process (docxtpl and docxtemplater load their libraries each time, as a script
would). docxtemplater is the open-source core (3.71.1); docxtpl 0.20.2.

| Workload | Fetlar | docxtpl | docxtemplater |
|---|---:|---:|---:|
| Report, 50 sections x 20 rows (about 50 pages, nested loops) | 0.01 s, 6.5 MB | 0.09 s, 49.8 MB | 0.10 s, 84.2 MB |
| 1,000 letters, all cores | 0.10 s, 14.4 MB | 1.54 s, 44.5 MB | 0.75 s, 186.9 MB |
| 1,000 letters, one thread | 0.13 s, 6.7 MB | (one thread) | (one thread) |

The report time is at the timer's resolution (0.01 s). Fetlar's time includes starting the process; reading and
compiling the template once and filling it 1,000 times from the library is what `fetlar fill --each` does.
The letters take 100 to 130 microseconds each, process start included.

Correctness probes (`fill_probe.py`, the same small templates through each tool, output read back with Fetlar and
checked by the Open XML validator; docxtpl with and without its `autoescape` option):

| Probe | Fetlar | docxtpl | docxtpl, autoescape | docxtemplater |
|---|---|---|---|---|
| a placeholder, `&` `<` `>` escaped | ok | wrong: invalid XML (2 validator errors) | ok | ok |
| a placeholder split over runs | ok | ok | ok | ok |
| a table row repeated per item | ok | ok | ok | ok |
| a placeholder in the header | ok | ok | ok | ok |
| markup in a value stays text | ok | wrong: the value becomes markup | ok | ok |
| an Arabic value gets Arabic bold and size | ok | wrong | wrong | wrong |
| a missing value is reported | error naming each missing placeholder | silent | silent | silent |

docxtpl and docxtemplater are good tools for what they do (docxtpl is full Jinja, with Python logic in the
template, which Fetlar deliberately lacks); the probes only compare what Fetlar was built for. Fetlar cases
in `check.py` (Word and Excel, validator, Office): arabic letter, invoice, certificate, nested lists, a mail merge
of 1,000 letters, an Excel report with 1,000 rows of formulas, and Excel structures (table, validation, conditional
format, defined names, merged cells and a formula on another sheet that follow the moved rows): all pass.
## Accuracy with Microsoft Office (2026-11-26)

Same cases, now with Excel / Word opening every file and saving a copy (`check.py` without `--no-office`). "Strict" = validator 0 errors, Office opens without repair, content 100% from the file and Office's copy, feature asserts hold. "Opened + content" = Office opened it and the text/values read back 100%, ignoring validator errors and missing features.

| Kind | Writer | Strict pass | Opened + content | Refused by Office |
|---|---|---:|---:|---:|
| xlsx | fetlar | 15/15 | 14/15 | 0 |
| xlsx | rust_xlsxwriter | 15/15 | 14/15 | 0 |
| xlsx | xlsxwriter | 14/15 | 13/15 | 0 |
| xlsx | excelize | 9/15 | 11/14 | 0 |
| xlsx | ClosedXML | 8/15 | 12/14 | 0 |
| xlsx | Apache POI XSSF | 3/15 | 8/12 | 0 |
| xlsx | openpyxl | 0/15 | 9/12 | 0 |
| xlsx | ExcelJS | 0/15 | 10/14 | 1 |
| docx | fetlar | 23/23 | 23/23 | 0 |
| docx | python-docx | 3/23 | 14/23 | 0 |
| docx | docx (npm) | 3/23 (19 unsupported by the adapter) | 3/23 | 0 |
| docx | Apache POI XWPF | 0/23 (21 unsupported by the adapter) | 0/23 | 0 |

The xlsx "opened + content" miss for fetlar and rust_xlsxwriter is the informational locale-format case read back with the reader build of this branch; the reader on main reads it correctly. The docx npm and POI adapters map only basic features, so their unsupported counts reflect the adapters, not necessarily the libraries.


## Template filling after the review (writer-templates)

All 8 fill cases pass with Word and Excel (no repair, Office's own copy reads back as expected), including the new
`fill-xlsx-groups` (group subtotals, a grand total, a running balance 110 / 105 / 125 and deleted rows with
`#REF!` and clipped ranges, all computed by Excel). The 40 writer cases still pass. `bench.py --fill`: the 50-table
report in 0.010 s, 1,000 letters in 0.10 s on all cores.
