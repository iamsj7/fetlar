# /// script
# requires-python = ">=3.11"
# dependencies = ["docxtpl", "xlsxwriter==3.3.4", "openpyxl==3.1.5", "python-docx==1.2.0", "pandas==3.1.1", "polars==2.2.0",
#                 "pyarrow==26.0.1", "duckdb==2.0.1", "numpy==2.5.5"]
# ///
"""Speed and memory of Office/CSV writers on the same large workloads, across ecosystems.

    uv run tools/writer-check/bench.py                 # default sizes, 3 runs each
    uv run tools/writer-check/bench.py --scale 0.1     # quick run
    uv run tools/writer-check/bench.py --only csv --select pandas
    uv run tools/writer-check/bench.py --writer 'mine=/path/to/my-writer {kind} {rows} {out}'

Workloads (each row: id, English name, Arabic name, amount with a number format, date, boolean):
  xlsx  300,000 rows x 6 columns (1.8 M cells), one right-to-left sheet
  docx  20,000 paragraphs (half Arabic, runs with bold) plus a heading and a 20 x 5 table every 200 paragraphs
  csv   1,000,000 rows x 6 columns, UTF-8 with Arabic

Each writer runs in its own cold process; wall time and peak memory (macOS `time -l`) are the median of --runs runs.
Every output is read back and checked: xlsx and docx with Fetlar (the worktree build, or $FETLAR), csv with Python's
csv module. A writer whose output is wrong or unreadable gets no time.
Other-language programs live in bench-adapters/<lang>/ and must be built first (see RESULTS.md).
Results: tools/writer-check/out/bench.json and a table on stdout.
"""
from __future__ import annotations

import argparse
import csv as pycsv
import datetime as dt
import importlib.metadata as md
import json
import os
import platform
import re
import shlex
import shutil
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
OUT = HERE / "out"
RUST = HERE / "rust-bench" / "target" / "release" / "writer-bench"
FETLAR = os.environ.get("FETLAR") or str(ROOT / "target" / "release" / "fetlar")
AD = HERE / "bench-adapters"
DOTNET_ROOT = os.path.expanduser("~/.dotnet")
JAVA_HOME = os.environ.get("JAVA_HOME") or "/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home"
SIZES = {"xlsx": 300_000, "docx": 20_000, "csv": 1_000_000}
HEAD = ["id", "name", "الاسم", "amount", "date", "paid"]


# ---------------------------------------------------------------------------------- Python workloads
# Run as `python bench.py --python <writer> <kind> <rows> <out>` in a child process, so each is measured alone.


def name(i):
    return f"Customer {i}"


def arabic(i):
    return f"العميل رقم {i} في الرياض"


def amount(i):
    return (i % 10_000) * 1.25


def py_xlsxwriter(rows, out, constant_memory=False):
    import xlsxwriter

    wb = xlsxwriter.Workbook(out, {"constant_memory": constant_memory})
    money = wb.add_format({"num_format": "#,##0.00"})
    date = wb.add_format({"num_format": "dd/mm/yyyy"})
    ws = wb.add_worksheet()
    ws.right_to_left()
    ws.write_row(0, 0, HEAD)
    for i in range(rows):
        r = i + 1
        ws.write_number(r, 0, i)
        ws.write_string(r, 1, name(i))
        ws.write_string(r, 2, arabic(i))
        ws.write_number(r, 3, amount(i), money)
        ws.write_datetime(r, 4, dt.datetime(2026, i % 12 + 1, i % 28 + 1), date)
        ws.write_boolean(r, 5, i % 2 == 0)
    wb.close()


def py_openpyxl(rows, out):
    from openpyxl import Workbook
    from openpyxl.cell import WriteOnlyCell

    wb = Workbook(write_only=True)
    ws = wb.create_sheet()
    ws.sheet_view.rightToLeft = True
    ws.append(HEAD)
    for i in range(rows):
        a = WriteOnlyCell(ws, value=amount(i))
        a.number_format = "#,##0.00"
        d = WriteOnlyCell(ws, value=dt.datetime(2026, i % 12 + 1, i % 28 + 1))
        d.number_format = "dd/mm/yyyy"
        ws.append([i, name(i), arabic(i), a, d, i % 2 == 0])
    wb.save(out)


def _columns(rows):
    import numpy as np

    ids = np.arange(rows)
    return (ids, ["Customer %d" % i for i in range(rows)], ["العميل رقم %d في الرياض" % i for i in range(rows)],
            (ids % 10_000) * 1.25, ids % 12 + 1, ids % 28 + 1)


def py_pandas_xlsx(rows, out, engine):
    import pandas as pd

    ids, nm, ar, amt, m, d = _columns(rows)
    df = pd.DataFrame({"id": ids, "name": nm, "الاسم": ar, "amount": amt,
                       "date": pd.to_datetime({"year": 2026, "month": m, "day": d}), "paid": ids % 2 == 0})
    with pd.ExcelWriter(out, engine=engine, datetime_format="dd/mm/yyyy") as w:
        df.to_excel(w, index=False, sheet_name="Sheet1")
        if engine == "xlsxwriter":
            w.sheets["Sheet1"].set_column(3, 3, None, w.book.add_format({"num_format": "#,##0.00"}))
            w.sheets["Sheet1"].right_to_left()
        else:  # openpyxl: a column number format would mean touching every cell afterwards, so none is set
            w.sheets["Sheet1"].sheet_view.rightToLeft = True


def py_polars_xlsx(rows, out):
    import polars as pl
    import xlsxwriter

    ids, nm, ar, amt, m, d = _columns(rows)
    df = pl.DataFrame({"id": ids, "name": nm, "الاسم": ar, "amount": amt,
                       "date": [dt.date(2026, int(a), int(b)) for a, b in zip(m, d)], "paid": ids % 2 == 0})
    wb = xlsxwriter.Workbook(out)
    df.write_excel(workbook=wb, worksheet="Sheet1", autofit=False, column_formats={"amount": "#,##0.00"},
                   dtype_formats={pl.Date: "dd/mm/yyyy"})
    wb.get_worksheet_by_name("Sheet1").right_to_left()
    wb.close()


def py_docx(rows, out):
    import docx

    d = docx.Document()
    for i in range(rows):
        if i % 200 == 0:
            d.add_heading(f"Section {i}", level=1)
            t = d.add_table(rows=20, cols=5)
            for r in range(20):
                for c in range(5):
                    t.cell(r, c).text = f"r{r}c{c}"
        if i % 2 == 0:
            p = d.add_paragraph(f"{name(i)} paid {amount(i):.2f} on time. ")
            p.add_run("Bold part.").bold = True
        else:
            d.add_paragraph(arabic(i))
    d.save(out)


def py_csv(rows, out):
    with open(out, "w", newline="", encoding="utf-8-sig") as f:
        w = pycsv.writer(f)
        w.writerow(HEAD)
        for i in range(rows):
            w.writerow([i, name(i), arabic(i), f"{amount(i):.2f}", f"2026-{i % 12 + 1:02d}-{i % 28 + 1:02d}", i % 2 == 0])


def _date_strings(m, d):
    import numpy as np

    return np.char.add(np.char.add("2026-", np.char.zfill(m.astype(str), 2)), np.char.add("-", np.char.zfill(d.astype(str), 2)))


def py_pandas_csv(rows, out):
    import pandas as pd

    ids, nm, ar, amt, m, d = _columns(rows)
    df = pd.DataFrame({"id": ids, "name": nm, "الاسم": ar, "amount": amt, "date": _date_strings(m, d),
                       "paid": pd.Series(ids % 2 == 0).map({True: "true", False: "false"})})
    df.to_csv(out, index=False, encoding="utf-8-sig", float_format="%.2f", lineterminator="\n")


def py_polars_csv(rows, out):
    import polars as pl

    ids, nm, ar, amt, m, d = _columns(rows)
    pl.DataFrame({"id": ids, "name": nm, "الاسم": ar, "amount": amt, "date": _date_strings(m, d),
                  "paid": ids % 2 == 0}).write_csv(out, float_precision=2, include_bom=True)


def py_pyarrow_csv(rows, out):
    import numpy as np
    import pyarrow as pa
    import pyarrow.csv as pc

    ids, nm, ar, amt, m, d = _columns(rows)
    t = pa.table({"id": ids, "name": nm, "الاسم": ar, "amount": np.char.mod("%.2f", amt), "date": _date_strings(m, d),
                  "paid": ids % 2 == 0})
    with open(out, "wb") as f:
        f.write(b"\xef\xbb\xbf")
        pc.write_csv(t, f)


def py_duckdb_csv(rows, out):
    import duckdb

    duckdb.sql(f"""COPY (SELECT i AS id, 'Customer ' || i AS name, 'العميل رقم ' || i || ' في الرياض' AS "الاسم",
        printf('%.2f', (i % 10000) * 1.25) AS amount, printf('2026-%02d-%02d', i % 12 + 1, i % 28 + 1) AS date,
        (i % 2 = 0) AS paid FROM range({rows}) t(i)) TO '{out}' (FORMAT csv, HEADER)""")


PYTHON = {
    "xlsx": {
        "xlsxwriter": py_xlsxwriter,
        "xlsxwriter (constant memory)": lambda r, o: py_xlsxwriter(r, o, True),
        "openpyxl (write-only)": py_openpyxl,
        "pandas to_excel (xlsxwriter engine)": lambda r, o: py_pandas_xlsx(r, o, "xlsxwriter"),
        "pandas to_excel (openpyxl engine)": lambda r, o: py_pandas_xlsx(r, o, "openpyxl"),
        "polars write_excel (xlsxwriter)": py_polars_xlsx,
    },
    "docx": {"python-docx": py_docx},
    "csv": {"python csv": py_csv, "pandas to_csv": py_pandas_csv, "polars write_csv": py_polars_csv,
            "pyarrow write_csv": py_pyarrow_csv, "duckdb COPY": py_duckdb_csv},
}
PY_DIST = {"xlsxwriter": "xlsxwriter", "xlsxwriter (constant memory)": "xlsxwriter", "openpyxl (write-only)": "openpyxl",
           "pandas to_excel (xlsxwriter engine)": "pandas", "pandas to_excel (openpyxl engine)": "pandas",
           "polars write_excel (xlsxwriter)": "polars", "python-docx": "python-docx", "python csv": None,
           "pandas to_csv": "pandas", "polars write_csv": "polars", "pyarrow write_csv": "pyarrow", "duckdb COPY": "duckdb"}
RUST_WRITERS = {
    "xlsx": {"rust_xlsxwriter": "xlsx", "rust_xlsxwriter (constant memory)": "xlsx-lowmem", "fetlar": "fetlar-xlsx",
             "fetlar (shared strings)": "fetlar-xlsx-shared"},
    "docx": {"docx-rs": "docx", "fetlar": "fetlar-docx"},
    "csv": {"rust csv": "csv", "fetlar": "fetlar-csv"},
}
RUST_DEP = {"rust_xlsxwriter": "rust_xlsxwriter", "rust_xlsxwriter (constant memory)": "rust_xlsxwriter",
            "docx-rs": "docx-rs", "rust csv": "csv"}


# ---------------------------------------------------------------------------------- other ecosystems


def _node(w):
    return ["node", str(AD / "node" / "bench.mjs"), w, "{rows}", "{out}"]


def _go(w):
    return [str(AD / "go" / "bin" / "writerbench"), w, "{rows}", "{out}"]


def _java(w):
    return [f"{JAVA_HOME}/bin/java", "-cp", f"{AD}/java/target/classes:{AD}/java/target/lib/*", "Bench", w, "{rows}", "{out}"]


def _dotnet(w):
    return [f"{DOTNET_ROOT}/dotnet", str(AD / "dotnet" / "bin" / "out" / "WriterBench.dll"), w, "{rows}", "{out}"]


# (kind, display name, language, version key in that language's `version` JSON, command)
EXTERNAL = [
    ("xlsx", "ExcelJS (streaming WorkbookWriter)", "Node", "exceljs", _node("exceljs-stream")),
    ("xlsx", "ExcelJS (normal)", "Node", "exceljs", _node("exceljs")),
    ("xlsx", "SheetJS (xlsx)", "Node", "sheetjs", _node("sheetjs")),
    ("xlsx", "excelize (StreamWriter)", "Go", "excelize", _go("xlsx-excelize")),
    ("xlsx", "Apache POI SXSSF (streaming)", "Java", "poi", _java("poi-sxssf")),
    ("xlsx", "Apache POI XSSF", "Java", "poi", _java("poi-xssf")),
    ("xlsx", "libxlsxwriter (constant memory)", "C", "libxlsxwriter", [str(AD / "c" / "bench"), "{rows}", "{out}"]),
    ("xlsx", "Open XML SDK (OpenXmlWriter, SAX)", ".NET", "open-xml-sdk", _dotnet("openxml-sax")),
    ("xlsx", "ClosedXML", ".NET", "closedxml", _dotnet("closedxml")),
    ("docx", "docx (npm)", "Node", "docx", _node("docx")),
    ("docx", "Apache POI XWPF", "Java", "poi", _java("poi-xwpf")),
    ("docx", "Open XML SDK (DOM)", ".NET", "open-xml-sdk", _dotnet("openxml-docx")),
    ("docx", "pandoc (Markdown input pre-generated)", "Haskell (CLI)", "pandoc", ["pandoc", "{md}", "-o", "{out}"]),
    ("csv", "csv-stringify", "Node", "csv-stringify", _node("csv-stringify")),
    ("csv", "Go encoding/csv", "Go", "go", _go("csv-go")),
    ("csv", "Apache Commons CSV", "Java", "commons-csv", _java("commons-csv")),
    ("csv", "CsvHelper", ".NET", "csvhelper", _dotnet("csvhelper")),
]
LANG_VERSION = {
    "Node": ["node", str(AD / "node" / "bench.mjs"), "version"],
    "Go": [str(AD / "go" / "bin" / "writerbench"), "version"],
    "Java": [f"{JAVA_HOME}/bin/java", "-cp", f"{AD}/java/target/classes:{AD}/java/target/lib/*", "Bench", "version"],
    ".NET": [f"{DOTNET_ROOT}/dotnet", str(AD / "dotnet" / "bin" / "out" / "WriterBench.dll"), "version"],
    "C": [str(AD / "c" / "bench"), "version"],
}


def lang_versions() -> dict:
    out: dict = {}
    for lang, cmd in LANG_VERSION.items():
        try:
            p = subprocess.run(cmd, capture_output=True, text=True, timeout=120)
            out[lang] = json.loads(p.stdout.strip().splitlines()[-1])
        except Exception:  # noqa: BLE001
            out[lang] = {}
    try:
        out["Haskell (CLI)"] = {"pandoc": subprocess.run(["pandoc", "--version"], capture_output=True, text=True).stdout.split()[1]}
    except Exception:  # noqa: BLE001
        out["Haskell (CLI)"] = {}
    return out


def rust_versions() -> dict:
    v = {}
    lock = (HERE / "rust-bench" / "Cargo.lock").read_text()
    for m in re.finditer(r'name = "([^"]+)"\nversion = "([^"]+)"', lock):
        v[m.group(1)] = m.group(2)
    try:
        v["fetlar"] = subprocess.run([FETLAR, "--version"], capture_output=True, text=True).stdout.split()[1]
    except Exception:  # noqa: BLE001
        pass
    return v


# ---------------------------------------------------------------------------------- measuring


def measure(cmd: list[str]) -> tuple[float, float]:
    """Wall seconds and peak memory in MB of one run (macOS /usr/bin/time -l)."""
    p = subprocess.run(["/usr/bin/time", "-l", *cmd], capture_output=True, text=True, timeout=3600)
    if p.returncode != 0:
        lines = [x for x in p.stderr.strip().splitlines() if "maximum resident" not in x]
        raise RuntimeError((lines[-1] if lines else f"exit {p.returncode}")[:200])
    real = float(re.search(r"([\d.]+) real", p.stderr).group(1))
    rss = int(re.search(r"(\d+)\s+maximum resident set size", p.stderr).group(1))
    return real, rss / 1e6


# ---------------------------------------------------------------------------------- read-back verification


def _fetlar_json(path: Path) -> dict:
    p = subprocess.run([FETLAR, "-t", "json", "--compact", "--max-cells", "50000000", str(path)],
                       capture_output=True, text=True, timeout=1800)
    if p.returncode != 0:
        raise ValueError(f"fetlar exit {p.returncode}: {p.stderr.strip()[:150]}")
    return json.loads(p.stdout)


def verify_xlsx(path: Path, rows: int) -> tuple[bool, str]:
    """Row count and every cell value (numbers by value). Number formats and RTL are reported, not required."""
    doc = _fetlar_json(path)
    tables = [b for pg in doc["pages"] for b in pg["blocks"] if b["type"] == "table"]
    if len(tables) != 1:
        return False, f"{len(tables)} tables"
    got = tables[0].get("rows") or [ln.split(" | ") for ln in tables[0]["text"].split("\n")]
    if len(got) != rows + 1:
        return False, f"{len(got)} rows, expected {rows + 1}"
    if [c.strip() for c in got[0]] != HEAD:
        return False, f"header {got[0]}"
    fmt_ok = True
    for i in range(rows):
        r = [c.strip() for c in got[i + 1]]
        try:
            ok = (r[0].replace(",", "") == str(i) and r[1] == name(i) and r[2] == arabic(i)
                  and abs(float(r[3].replace(",", "")) - amount(i)) < 1e-9 and r[5].upper() == ("TRUE" if i % 2 == 0 else "FALSE"))
        except (ValueError, IndexError):
            ok = False
        if not ok:
            return False, f"row {i}: {r}"
        if i < 50 and (r[3] != f"{amount(i):,.2f}" or r[4] != f"{i % 28 + 1:02d}/{i % 12 + 1:02d}/2026"):
            fmt_ok = False
    notes = []
    if not fmt_ok:
        notes.append("number/date format not as written")
    if not any(b.get("rtl") for pg in doc["pages"] for b in pg["blocks"]):
        notes.append("sheet not RTL")
    return True, "; ".join(notes)


def verify_docx(path: Path, rows: int) -> tuple[bool, str]:
    doc = _fetlar_json(path)
    blocks = [b for pg in doc["pages"] for b in pg["blocks"] if b["type"] in ("paragraph", "heading", "table")]
    exp: list[tuple[str, str]] = []
    for i in range(rows):
        if i % 200 == 0:
            exp.append(("p", f"Section {i}"))
            exp.append(("table", ""))
        exp.append(("p", f"{name(i)} paid {amount(i):.2f} on time. Bold part." if i % 2 == 0 else arabic(i)))
    if len(blocks) != len(exp):
        return False, f"{len(blocks)} blocks, expected {len(exp)}"
    for n, (b, (k, t)) in enumerate(zip(blocks, exp)):
        if k == "table":
            ok = b["type"] == "table" and len(b.get("rows", [])) == 20 and b["rows"][19][4] == "r19c4"
        else:
            ok = b["type"] != "table" and b["text"].strip() == t
        if not ok:
            return False, f"block {n}: {b.get('text', '')[:60]!r}"
    return True, "" if any(b["type"] == "heading" for b in blocks) else "headings read as plain paragraphs"


def verify_csv(path: Path, rows: int) -> tuple[bool, str]:
    with open(path, newline="", encoding="utf-8-sig") as f:
        rd = pycsv.reader(f)
        if next(rd) != HEAD:
            return False, "header"
        n = -1
        for n, r in enumerate(rd):
            e = [str(n), name(n), arabic(n), f"{amount(n):.2f}", f"2026-{n % 12 + 1:02d}-{n % 28 + 1:02d}"]
            if r[:5] != e or len(r) != 6 or r[5].lower() != ("true" if n % 2 == 0 else "false"):
                return False, f"row {n}: {r}"
        if n + 1 != rows:
            return False, f"{n + 1} rows, expected {rows}"
    return True, ""


VERIFY = {"xlsx": verify_xlsx, "docx": verify_docx, "csv": verify_csv}


def make_markdown(rows: int, path: Path) -> None:
    """The docx workload as Markdown for pandoc."""
    with open(path, "w", encoding="utf-8") as f:
        for i in range(rows):
            if i % 200 == 0:
                f.write(f"# Section {i}\n\n")
                f.write("| " + " | ".join(f"r0c{c}" for c in range(5)) + " |\n|" + "---|" * 5 + "\n")
                for r in range(1, 20):
                    f.write("| " + " | ".join(f"r{r}c{c}" for c in range(5)) + " |\n")
                f.write("\n")
            f.write((f"{name(i)} paid {amount(i):.2f} on time. **Bold part.**" if i % 2 == 0 else arabic(i)) + "\n\n")


# ---------------------------------------------------------------------------------- template filling
# `--fill`: fill a 50-page report (nested loops, tables) and a 1,000-letter mail merge with Fetlar, docxtpl and
# docxtemplater. The same content is built as a template in each tool's own syntax (with `fetlar write`), the
# same data goes in, every output is read back with Fetlar and checked.

FILL_SECTIONS, FILL_ROWS, FILL_LETTERS = 50, 20, 1000


def fill_data(sections: int, rows: int, letters: int) -> tuple[dict, dict]:
    secs = []
    for s in range(sections):
        secs.append({"title": f"القسم {s + 1}: Section {s + 1}",
                     "intro": "نص تمهيدي للقسم " + ("وصف مفصل للأعمال والمخرجات المتوقعة " * 12) + f"({s})",
                     "owner": f"Owner {s}", "date": "2026-03-01",
                     "rows": [{"name": f"بند {s}.{r}", "qty": str(r % 7 + 1), "price": f"{10 + r * 0.5:.2f}",
                               "amount": f"{(r % 7 + 1) * (10 + r * 0.5):.2f}"} for r in range(rows)]})
    report = {"title": "Annual report تقرير سنوي", "sections": secs}
    people = [{"id": 1000 + i, "name": f"محمد {i}" if i % 2 else f"Sara {i}", "amount": f"{100 + i * 0.25:,.2f}",
               "city": "الرياض" if i % 3 else "Muscat"} for i in range(letters)]
    return report, {"authority": "مكتب الخدمات", "people": people}


def fill_templates(kind: str, syntax: str) -> dict:
    """Writer input for the report (`kind` report) or the letter (`letters`) in one tool's syntax."""
    if syntax == "fetlar":
        loop = lambda n, v: "{{#%s}}" % n  # noqa: E731
        opn, cls, var = (lambda n, it: "{{#%s}}" % n), (lambda n: "{{/%s}}" % n), (lambda it, f: "{{%s}}" % f)
    elif syntax == "docxtemplater":
        opn, cls, var = (lambda n, it: "{#%s}" % n), (lambda n: "{/%s}" % n), (lambda it, f: "{%s}" % f)
    else:  # docxtpl: Jinja
        opn = lambda n, it: "{%%p for %s in %s %%}" % (it, n)  # noqa: E731
        cls = lambda n: "{%p endfor %}"  # noqa: E731
        var = lambda it, f: "{{ %s%s }}" % (it + "." if it else "", f)  # noqa: E731
    if kind == "letters":
        v = lambda f: var("", f)  # noqa: E731
        return {"kind": "docx", "blocks": [
            {"type": "paragraph", "text": f"{v('authority')} — {v('city')}"},
            {"type": "paragraph", "text": f"Dear {v('name')}, your balance is {v('amount')}."},
            {"type": "paragraph", "text": f"Reference {v('id')}. Thank you, {v('authority')}."}]}
    s = lambda f: var("s", f)  # noqa: E731
    r = lambda f: var("r", f)  # noqa: E731
    if syntax == "docxtpl":
        rows = [["Item", "Qty", "Price", "Amount"], ["{%tr for r in s.rows %}", "", "", ""],
                [r("name"), r("qty"), r("price"), r("amount")], ["{%tr endfor %}", "", "", ""]]
    else:
        first = opn("rows", "r")
        rows = [["Item", "Qty", "Price", "Amount"], [first + (var("", "name") if syntax == "fetlar" else "{name}"),
                "{qty}" if syntax == "docxtemplater" else "{{qty}}", "{price}" if syntax == "docxtemplater" else "{{price}}",
                ("{amount}" if syntax == "docxtemplater" else "{{amount}}") + cls("rows")]]
    return {"kind": "docx", "blocks": [
        {"type": "heading", "level": 1, "text": var("", "title")},
        {"type": "paragraph", "text": opn("sections", "s")},
        {"type": "heading", "level": 2, "text": s("title")},
        {"type": "paragraph", "text": s("intro")},
        {"type": "paragraph", "text": f"Prepared by {s('owner')} on {s('date')}."},
        {"type": "table", "header_rows": 1, "rows": rows},
        {"type": "paragraph", "text": cls("sections")}]}


def verify_fill_report(path: Path, sections: int, rows: int) -> tuple[bool, str]:
    blocks = _fetlar_json(path)["pages"][0]["blocks"]
    tables = [b for b in blocks if b["type"] == "table"]
    good = len(tables) == sections and all(len(t["rows"]) == rows + 1 for t in tables)
    left = any("{" in (b.get("text") or "") for b in blocks)
    return good and not left, f"{len(tables)} tables" + (", placeholders left" if left else "")


def verify_fill_letters(folder: Path, n: int) -> tuple[bool, str]:
    files = sorted(folder.glob("*.docx"))
    if len(files) != n:
        return False, f"{len(files)} files"
    ok = True
    for f in (files[0], files[len(files) // 2], files[-1]):
        i = int(f.stem.split("-")[-1])
        text = " ".join(b.get("text", "") for b in _fetlar_json(f)["pages"][0]["blocks"])
        ok &= f"Reference {i}." in text and "{" not in text
    return ok, f"{len(files)} files"


def py_fill(args: list[str]) -> None:
    mode, tpl, data, out = args
    from docxtpl import DocxTemplate

    d = json.loads(Path(data).read_text())
    if mode == "report":
        t = DocxTemplate(tpl)
        t.render(d)
        t.save(out)
        return
    Path(out).mkdir(exist_ok=True)
    for p in d["people"]:
        t = DocxTemplate(tpl)
        t.render({**d, **p})
        t.save(str(Path(out) / f"letter-{p['id']}.docx"))


def fill_bench(args) -> None:
    sections, rows, letters = (max(1, int(x * args.scale)) for x in (FILL_SECTIONS, FILL_ROWS, FILL_LETTERS))
    report, merge = fill_data(sections, rows, letters)
    tmp = Path(tempfile.mkdtemp(prefix="fill-bench-"))
    node = AD / "node" / "case-fill.mjs"
    versions = {"fetlar": "worktree build", "docxtpl": md.version("docxtpl")}
    if (AD / "node" / "node_modules" / "docxtemplater").exists():
        versions["docxtemplater"] = json.loads((AD / "node" / "node_modules" / "docxtemplater" / "package.json").read_text())["version"]
    tools = {}
    for syntax in ("fetlar", "docxtpl", "docxtemplater"):
        for kind in ("report", "letters"):
            j = tmp / f"{syntax}-{kind}.json"
            j.write_text(json.dumps(fill_templates(kind, syntax), ensure_ascii=False))
            tools[(syntax, kind)] = tmp / f"{syntax}-{kind}.docx"
            subprocess.run([FETLAR, "write", str(j), "-o", str(tools[(syntax, kind)])], check=True)
    (tmp / "report.json").write_text(json.dumps(report, ensure_ascii=False))
    (tmp / "merge.json").write_text(json.dumps(merge, ensure_ascii=False))
    py = lambda t, k, d, o: [sys.executable, __file__, "--python-fill", k, str(t), str(d), str(o)]  # noqa: E731
    jobs = [("report", f"{sections} sections x {rows} rows (about {sections} pages)", [
        ("fetlar", [FETLAR, "fill", str(tools[("fetlar", "report")]), str(tmp / "report.json"), "-o", "{out}"]),
        ("docxtpl", py(tools[("docxtpl", "report")], "report", tmp / "report.json", "{out}")),
        ("docxtemplater", ["node", str(node), "report", str(tools[("docxtemplater", "report")]), str(tmp / "report.json"), "{out}"])]),
            ("letters", f"{letters} letters", [
        ("fetlar (all cores)", [FETLAR, "fill", str(tools[("fetlar", "letters")]), str(tmp / "merge.json"), "--each", "people", "--name", "letter-{id}", "-o", "{out}"]),
        ("fetlar (1 thread)", ["env", "FETLAR_THREADS=1", "RAYON_NUM_THREADS=1", FETLAR, "fill", str(tools[("fetlar", "letters")]), str(tmp / "merge.json"), "--each", "people", "--name", "letter-{id}", "-o", "{out}"]),
        ("docxtpl", py(tools[("docxtpl", "letters")], "letters", tmp / "merge.json", "{out}")),
        ("docxtemplater", ["node", str(node), "letters", str(tools[("docxtemplater", "letters")]), str(tmp / "merge.json"), "{out}"])])]
    results = []
    for kind, label, tool_cmds in jobs:
        for name, cmd in tool_cmds:
            out = tmp / f"out-{kind}-{re.sub(r'[^a-z0-9]+', '-', name.lower())}"
            if kind == "report":
                out = out.with_suffix(".docx")
            runs, err = [], None
            for _ in range(args.runs):
                shutil.rmtree(out, ignore_errors=True)
                out.unlink(missing_ok=True) if out.is_file() else None
                try:
                    runs.append(measure([c.replace("{out}", str(out)) for c in cmd]))
                except Exception as e:  # noqa: BLE001
                    err = str(e)[:200]
                    break
            r = {"workload": kind, "what": label, "tool": name}
            if err:
                r["error"] = err
            else:
                ok, note = verify_fill_report(out, sections, rows) if kind == "report" else verify_fill_letters(out, letters)
                r.update(correct=ok, note=note, seconds=round(statistics.median(x[0] for x in runs), 3),
                         peak_mb=round(statistics.median(x[1] for x in runs), 1))
            results.append(r)
            print(f"{kind:8s} {name:20s} " + (r.get("error") or f"{r['seconds']:8.3f} s {r['peak_mb']:8.1f} MB  {'correct' if r['correct'] else 'WRONG'}  {r['note']}"), flush=True)
    OUT.mkdir(exist_ok=True)
    (OUT / "bench-fill.json").write_text(json.dumps({"versions": versions, "scale": args.scale, "runs": args.runs, "results": results}, ensure_ascii=False, indent=1))


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--python", nargs=4, metavar=("WRITER", "KIND", "ROWS", "OUT"), help=argparse.SUPPRESS)
    ap.add_argument("--python-fill", nargs=4, metavar=("MODE", "TEMPLATE", "DATA", "OUT"), help=argparse.SUPPRESS)
    ap.add_argument("--fill", action="store_true", help="template filling: Fetlar, docxtpl and docxtemplater")
    ap.add_argument("--scale", type=float, default=1.0, help="multiply the workload sizes")
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--only", help="xlsx, docx or csv")
    ap.add_argument("--select", help="only writers whose name contains this (case-insensitive)")
    ap.add_argument("--writer", action="append", default=[],
                    help="extra writer as NAME=COMMAND with {kind}, {rows} and {out}")
    args = ap.parse_args()

    if args.python_fill:
        py_fill(args.python_fill)
        return 0
    if args.fill:
        fill_bench(args)
        return 0
    if args.python:
        w, kind, rows, out = args.python
        PYTHON[kind][w](int(rows), out)
        return 0

    langs = lang_versions()
    rv = rust_versions()
    meta = {"date": dt.date.today().isoformat(),
            "machine": subprocess.run(["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True, text=True).stdout.strip(),
            "os": platform.platform(), "python": platform.python_version(), "runs": args.runs, "scale": args.scale,
            "fetlar": FETLAR, "languages": langs, "rust": rv}
    results = []
    tmp = Path(tempfile.mkdtemp(prefix="writer-bench-"))
    for kind, base in SIZES.items():
        if args.only and kind != args.only:
            continue
        rows = max(1, int(base * args.scale))
        writers: dict[str, dict] = {}
        for w in PYTHON[kind]:
            d = PY_DIST[w]
            writers[w] = {"cmd": [sys.executable, __file__, "--python", w, kind, str(rows), "{out}"], "lang": "Python",
                          "version": md.version(d) if d else platform.python_version() + " (stdlib)"}
        if RUST.exists():
            for w, k in RUST_WRITERS[kind].items():
                writers[w] = {"cmd": [str(RUST), k, str(rows), "{out}"], "lang": "Rust",
                              "version": rv.get(RUST_DEP.get(w, "fetlar"), "?")}
        for k, w, lang, vkey, cmd in EXTERNAL:
            if k == kind and (Path(cmd[0]).exists() or cmd[0] in ("node", "pandoc")):
                writers[w] = {"cmd": cmd, "lang": lang, "version": langs.get(lang, {}).get(vkey, "?")}
        for spec in args.writer:
            n, cmd = spec.split("=", 1)
            writers[n] = {"cmd": shlex.split(cmd.replace("{kind}", kind).replace("{rows}", str(rows))), "lang": "?", "version": "?"}
        if kind == "docx":
            writers["fetlar"] = {"cmd": None, "lang": "Rust", "version": rv.get("fetlar", "?"), "skip": "not built yet"}
        md_path = tmp / "workload.md"
        if kind == "docx":
            make_markdown(rows, md_path)
        for w, info in writers.items():
            if args.select and args.select.lower() not in w.lower():
                continue
            r = {"kind": kind, "rows": rows, "writer": w, "language": info["lang"], "version": info["version"]}
            if info.get("skip"):
                r["error"] = info["skip"]
                results.append(r)
                print(f"{kind:5s} {rows:>9,} {w:46s} {info['skip']}", flush=True)
                continue
            out = tmp / f"{re.sub(r'[^a-z0-9]+', '-', w.lower())}.{kind}"
            runs, err = [], None
            cmd = [c.replace("{out}", str(out)).replace("{md}", str(md_path)).replace("{rows}", str(rows)) for c in info["cmd"]]
            for _ in range(args.runs):
                out.unlink(missing_ok=True)
                try:
                    runs.append(measure(cmd))
                except Exception as e:  # noqa: BLE001
                    err = str(e)[:200]
                    break
            ok, note = False, ""
            if not err and out.exists():
                try:
                    ok, note = VERIFY[kind](out, rows)
                except Exception as e:  # noqa: BLE001
                    ok, note = False, f"read-back failed: {e}"[:200]
            if err or not ok:
                r["error"] = err or f"read-back: {note}"
                r["readable"] = False
            else:
                r.update(readable=True, seconds=round(statistics.median(x[0] for x in runs), 3),
                         peak_mb=round(statistics.median(x[1] for x in runs), 1), size_mb=round(out.stat().st_size / 1e6, 2))
                if note:
                    r["note"] = note
            results.append(r)
            shown = r.get("error") or f"{r['seconds']:8.2f} s {r['peak_mb']:8.1f} MB peak {r['size_mb']:7.2f} MB file  {r.get('note', '')}"
            print(f"{kind:5s} {rows:>9,} {w:46s} {shown}", flush=True)
            out.unlink(missing_ok=True)
        OUT.mkdir(exist_ok=True)
        (OUT / "bench.json").write_text(json.dumps({"meta": meta, "results": results}, ensure_ascii=False, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
