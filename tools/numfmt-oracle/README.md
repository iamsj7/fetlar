# numfmt-oracle

Excel for Mac is the reference for how a number looks in a cell. These scripts ask it, and the answers it gave
are kept here (`*_out.json`) so the tests and fixtures can be rebuilt without Excel.

## Files

| File | What it is |
| --- | --- |
| `oracle.py` | Drives Excel: writes a workbook with one cell per `[value, format code]` case (an optional third element `true` makes it a 1904 workbook), opens it with `update links do not update links`, reads each cell's text and writes the list of texts. Excel is killed after 45 s if a dialog blocks it. |
| `gen_*.py` | Generators of the case lists (`*.json`). `gen_new.py` has the most recent ones. |
| `<name>.json` / `<name>_out.json` | A case list and Excel's answers, one text per case, in the same order. A result of only `#` means the cell was too narrow (the column is 120 wide). |
| `pat_all.json` | Digit patterns with literals and engineering notation, as `[[value, code], text]` pairs. |
| `probe_1..11` | Fraction limits, 16th-digit rounding ties, 1904 Hijri dates and negative values, General, the 201 custom format codes of the sample workbooks on 12 values, text sections and patterns without integer placeholders, 4,509 (value, format) pairs and 7,000 General values taken from the sample workbooks (numbers only). |
| `uaq_out.json`, `uaq_table.json` | Umm al-Qura: `dd/mm/yyyy` for serials 1 to 79,999 and the month-length table derived from it (also in `crates/fetlar/src/numfmt/hijri.rs`). |
| `mk_tsv.py` | Builds `crates/fetlar/tests/fixtures/numfmt_excel.tsv` from the older answers (fractions, locales, calendars, digits). |
| `mk_fixtures.py` | Builds `numfmt_excel_more.tsv`, `numfmt_excel_1904.tsv`, `numfmt_uaq_month_starts.tsv` and `uaq_table.json` from the newer answers. |
| `tiefit.py` | The analysis that found how Excel rounds a time to whole seconds. |

`numfmt_excel_numbers.tsv` and `numfmt_excel_general.tsv` come from `num*`, `neg*`, `rnd*` and `gen*`.

## Regenerating a fixture from the saved answers

```sh
cd tools/numfmt-oracle
uv run mk_fixtures.py          # newer fixtures
uv run mk_tsv.py ../../crates/fetlar/tests/fixtures/numfmt_excel.tsv
```

## Asking Excel something new

Needs Microsoft Excel for Mac, Automation permission for the terminal, and only small workbooks you generate
yourself (never open someone else's file in Excel for this).

```sh
cat > cases.json <<'EOF'
[[45231, "[$-F800]"], [-5, "dd/mm/yyyy", true], [0.000123, "# ?/?"]]
EOF
uv run --with xlsxwriter oracle.py cases.json cases_out.json
```

Copy both files here as `probe_N.json` / `probe_N_out.json`, add the name to the list in `mk_fixtures.py`,
rerun it, and add the expected behaviour to the code until `cargo test -p fetlar` passes.

## What the tests found out about Excel (for Mac, US English)

- Conditions, digit patterns, General, fraction limits and out-of-range dates are described in the doc comments of
  `numfmt.rs` (`choose`, `general`), `numfmt/number.rs` and `numfmt/fraction.rs`.
- A number that does not fit shows as `####`: Excel fills the width of the column, which a file does not say,
  so Fetlar writes four `#`.
- `[$-F800]` and `[$-x-sysdate]` give the long date ("Wednesday, November 1, 2023"), `[$-F400]` and
  `[$-x-systime]` the time ("12:00:00 AM"), in the format of Excel for Mac with US English settings; the rest
  of the section is ignored.
