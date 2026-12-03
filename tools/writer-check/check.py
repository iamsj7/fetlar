# /// script
# requires-python = ">=3.11"
# dependencies = ["xlsxwriter", "openpyxl", "python-docx", "lxml"]
# ///
"""Acceptance checks for Office file writers (.xlsx, .docx, .csv).

Each case in cases/ describes content. Every writer ("adapter") makes a file from each case it can; then each
file is checked:

  package   the zip, [Content_Types].xml, relationships and every XML part are well formed
  schema    Microsoft's Open XML SDK validator (ooxml-validate/) finds no errors
  office    Microsoft Office opens it without repair and saves its own copy (office.sh)
  content   Fetlar reads back the expected content, from the file and from Office's copy
  features  XML assertions (e.g. a right-to-left sheet, centered text) hold in the file and in Office's copy,
            so Office understood each feature the way the writer meant it

    uv run tools/writer-check/check.py                     # every case, every built-in adapter
    uv run tools/writer-check/check.py --only docx --no-office
    uv run tools/writer-check/check.py --writer 'fetlar=fetlar write {case} -o {out}'

Results: tools/writer-check/out/<adapter>/<case>.<ext>, out/report.json and a table on stdout.
"""
from __future__ import annotations

import argparse
import csv
import datetime as dt
import difflib
import io
import json
import os
import shlex
import shutil
import subprocess
import sys
import time
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
CASES = HERE / "cases"
OUT = HERE / "out"
VALIDATOR = HERE / "ooxml-validate" / "bin" / "out" / "OoxmlValidate"
FETLAR = os.environ.get("FETLAR") or str(HERE.parent.parent / "target" / "release" / "fetlar")

NS = {
    "w": "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
    "s": "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
    "r": "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
    "a": "http://schemas.openxmlformats.org/drawingml/2006/main",
    "wp": "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing",
    "pic": "http://schemas.openxmlformats.org/drawingml/2006/picture",
    "asvg": "http://schemas.microsoft.com/office/drawing/2016/SVG/main",
    "vt": "http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes",
    "cust": "http://schemas.openxmlformats.org/officeDocument/2006/custom-properties",
    "ep": "http://schemas.openxmlformats.org/officeDocument/2006/extended-properties",
    "cp": "http://schemas.openxmlformats.org/package/2006/metadata/core-properties",
    "dc": "http://purl.org/dc/elements/1.1/",
    "rel": "http://schemas.openxmlformats.org/package/2006/relationships",
    "ct": "http://schemas.openxmlformats.org/package/2006/content-types",
}


class Unsupported(Exception):
    """The adapter's library cannot express a feature of the case."""


# ---------------------------------------------------------------------------------------------- cases


def expand(v):
    """`LONG_TEXT_<n>` stands for a long mixed Latin and Arabic string of n characters."""
    if isinstance(v, str) and v.startswith("LONG_TEXT_"):
        n = int(v.removeprefix("LONG_TEXT_"))
        unit = "Lorem ipsum نص عربي طويل 0123456789 "
        return (unit * (n // len(unit) + 1))[:n]
    if isinstance(v, list):
        return [expand(x) for x in v]
    if isinstance(v, dict):
        return {k: expand(x) for k, x in v.items()}
    return v


def load_cases(only: str | None) -> list[dict]:
    cases = []
    for p in sorted(CASES.glob("*.json")):
        if only and only not in p.stem:
            continue
        c = expand(json.loads(p.read_text()))
        c["name"] = p.stem
        if c["kind"] == "fill":  # a template filled with data: judged as the kind of file it makes
            c["fill"] = True
            c["kind"] = c["target"]
            if c.get("generate"):
                GENERATORS[c["generate"]](c)
        cases.append(c)
    return cases


# ---------------------------------------------------------------------------------------------- template cases
# `{"kind": "fill", "target": "docx" | "xlsx", "template": <input of fetlar write>, "data": ..., plus what the
# result must read as (`blocks` or `expect`, `asserts`)}`. The template is made by `fetlar write`, filled by
# `fetlar fill` with a fixed date, and the result checked like any other file. `generate` names a function that
# builds `data` and the expectation for the big cases.


def fmt_money(x: float) -> str:
    return f"{x:,.2f}"


def gen_xlsx_report(case: dict) -> None:
    n = case["rows"]
    items, rows, total = [], [], 0.0
    for i in range(n):
        qty, price = i % 7 + 1, 10 + (i % 13) * 0.5
        items.append({"id": i + 1, "name": f"صنف {i + 1}", "qty": qty, "price": price})
        amount = qty * price
        total += amount
        rows.append([str(i + 1), f"صنف {i + 1}", str(qty), fmt_money(price), fmt_money(amount)])
    case["data"] = {"title": "تقرير المبيعات", "who": "قسم المبيعات", "items": items}
    head = [["تقرير المبيعات"], ["الرقم", "الصنف", "الكمية", "السعر", "المبلغ"]]
    tail = [["الإجمالي", fmt_money(total)], ["أعدّه: قسم المبيعات"]]
    case["expect"] = {"Report": head + rows + tail}
    # What the file itself says before Excel calculates: no stored results for the formulas.
    case["expect_raw"] = {"Report": head + [r[:4] for r in rows] + [["الإجمالي"], ["أعدّه: قسم المبيعات"]]}


def gen_mail_merge(case: dict) -> None:
    n = case["rows"]
    people = [{"id": 1000 + i, "name": f"محمد {i}" if i % 2 else f"Sara {i}", "amount": 100 + i * 0.25} for i in range(n)]
    case["data"] = {"authority": "مكتب الخدمات", "people": people}
    case["each"] = {"path": "people", "name": "letter-{id}"}
    case["each_expect"] = "Dear {name}, your balance is {amount:,.2f}."


GENERATORS = {"xlsx_report": gen_xlsx_report, "mail_merge": gen_mail_merge}


# ---------------------------------------------------------------------------------------------- adapters


BORDER_STYLES = {"thin": 1, "medium": 2, "dashed": 3, "dotted": 4, "thick": 5, "double": 6, "hair": 7}
SIDES = ("left", "right", "top", "bottom")


def style_of(cell: dict) -> dict:
    """The cell's `style` with the older `fmt` and `bold` shortcuts folded in."""
    st = json.loads(json.dumps(cell.get("style") or {}))
    if cell.get("fmt"):
        st["num_format"] = cell["fmt"]
    if cell.get("bold"):
        st.setdefault("font", {})["bold"] = True
    return st


def border_sides(border: dict) -> dict:
    """`{"all": b, "left": b, ...}` to one border per side."""
    out = {}
    for side in SIDES:
        b = border.get(side) or border.get("all")
        if b:
            out[side] = b
    return out


def xlsxwriter_props(st: dict, wrap_text: bool) -> dict:
    props: dict = {}
    if st.get("num_format"):
        props["num_format"] = st["num_format"]
    font = st.get("font", {})
    for k, key in (("bold", "bold"), ("italic", "italic"), ("size", "font_size"), ("name", "font_name")):
        if font.get(k) is not None:
            props[key] = font[k]
    if font.get("color"):
        props["font_color"] = "#" + font["color"]
    if font.get("strike"):
        props["font_strikeout"] = True
    if font.get("underline"):
        props["underline"] = {"single": 1, "double": 2}[font["underline"]]
    if st.get("fill"):
        props["pattern"] = 1
        props["bg_color"] = "#" + st["fill"]
    for side, b in border_sides(st.get("border", {})).items():
        props[side] = BORDER_STYLES[b["style"]]
        if b.get("color"):
            props[side + "_color"] = "#" + b["color"]
    al = st.get("align", {})
    if al.get("h"):
        props["align"] = {"center_across": "center_across"}.get(al["h"], al["h"])
    if al.get("v"):
        props["valign"] = {"middle": "vcenter", "center": "vcenter"}.get(al["v"], al["v"])
    if al.get("wrap") or wrap_text:
        props["text_wrap"] = True
    if al.get("indent"):
        props["indent"] = al["indent"]
    if al.get("rotation") is not None:
        props["rotation"] = 270 if al["rotation"] == "stacked" else al["rotation"]
    if al.get("shrink"):
        props["shrink"] = True
    if al.get("rtl"):
        props["reading_order"] = 2
    return props


def xlsxwriter_write(case: dict, out: Path) -> None:
    import xlsxwriter
    from xlsxwriter.utility import xl_rowcol_to_cell

    wb = xlsxwriter.Workbook(out, {"strings_to_numbers": False, "strings_to_formulas": False, "strings_to_urls": False,
                                   "use_future_functions": True})
    formats: dict[str, object] = {}

    def add_fmt(props: dict):
        key = json.dumps(props, sort_keys=True)
        if key not in formats:
            formats[key] = wb.add_format(props)
        return formats[key]

    def fmt(cell):
        props = xlsxwriter_props(style_of(cell), "\n" in str(cell.get("v") or ""))
        return add_fmt(props) if props else None

    def color_fmt(d: dict):
        props = {}
        if d.get("font_color"):
            props["font_color"] = "#" + d["font_color"]
        if d.get("fill"):
            props["bg_color"] = "#" + d["fill"]
        if d.get("bold"):
            props["bold"] = True
        return add_fmt(props)

    for nm in case.get("names", []):
        wb.define_name(nm["name"], nm["ref"])

    for sh in case["sheets"]:
        ws = wb.add_worksheet(sh["name"])
        if sh.get("rtl"):
            ws.right_to_left()
        for i, col in enumerate(sh.get("cols", [])):
            opts = {"hidden": True} if i in sh.get("hidden_cols", []) else {}
            if "width" in col or opts:
                ws.set_column(i, i, col.get("width"), None, opts)
        for i in sh.get("hidden_cols", []):
            if i >= len(sh.get("cols", [])):
                ws.set_column(i, i, None, None, {"hidden": True})
        for row, h in sh.get("row_heights", {}).items():
            ws.set_row(int(row) - 1, h)
        for row in sh.get("hidden_rows", []):
            ws.set_row(row - 1, sh.get("row_heights", {}).get(str(row)), None, {"hidden": True})
        for g in sh.get("outline_rows", []):
            for r in range(g["from"], g["to"] + 1):
                ws.set_row(r - 1, None, None, {"level": g["level"], "hidden": bool(g.get("hidden"))})
            if g.get("collapsed"):
                ws.set_row(g["to"], None, None, {"collapsed": True})
        if "freeze" in sh:
            ws.freeze_panes(*sh["freeze"])
        merged = {}
        for m in sh.get("merges", []):
            merged[m] = True
        for r, row in enumerate(sh["rows"]):
            for c, cell in enumerate(row):
                f = fmt(cell)
                v = cell.get("v")
                if "f" in cell:
                    ws.write_formula(r, c, "=" + cell["f"], f, v if v is not None else 0)
                elif v is None:
                    ws.write_blank(r, c, None, f)
                elif cell.get("t") == "date":
                    ws.write_datetime(r, c, dt.datetime.fromisoformat(cell["v"]), f or add_fmt({"num_format": "yyyy-mm-dd"}))
                elif isinstance(v, bool):
                    ws.write_boolean(r, c, v, f)
                elif isinstance(v, (int, float)):
                    ws.write_number(r, c, v, f)
                else:
                    ws.write_string(r, c, v, f)
                link = cell.get("link")
                if link:
                    url = link["url"] if "url" in link else f"internal:'{link['sheet']}'!{link['cell']}"
                    ws.write_url(r, c, url, f, string=v if isinstance(v, str) else None)
                if cell.get("comment"):
                    ws.write_comment(r, c, cell["comment"])
        for m in merged:
            first = sh["rows"][0][0] if m.startswith("A1") else None
            a, b = m.split(":")
            (r1, c1), (r2, c2) = _a1(a), _a1(b)
            v = sh["rows"][r1][c1]["v"] if r1 < len(sh["rows"]) and c1 < len(sh["rows"][r1]) else ""
            ws.merge_range(r1, c1, r2, c2, v, fmt(sh["rows"][r1][c1]) if first else None)
        for t in sh.get("tables", []):
            ws.add_table(t["range"], {"style": t.get("style", "Table Style Medium 9"),
                                      "columns": [{"header": h} for h in t["columns"]],
                                      "name": t.get("name"), "autofilter": t.get("autofilter", True)})
        if sh.get("autofilter"):
            ws.autofilter(sh["autofilter"])
        for v in sh.get("validations", []):
            if v["type"] == "list":
                opts = {"validate": "list", "source": v["source"]}
            else:
                opts = {"validate": "integer", "criteria": "between", "minimum": v["min"], "maximum": v["max"]}
            if v.get("error"):
                opts.update(error_title="Invalid", error_message=v["error"])
            ws.data_validation(v["range"], opts)
        for cf in sh.get("cond_formats", []):
            if cf["type"] == "cell":
                ws.conditional_format(cf["range"], {"type": "cell", "criteria": cf["op"],
                                                    "value": ("\"" + cf["value"].replace("\"", "\"\"") + "\"") if isinstance(cf["value"], str) else cf["value"],
                                                    "format": color_fmt(cf)})
            elif cf["type"] == "color_scale":
                lo, mid, hi = ["#" + x for x in cf["colors"]]
                ws.conditional_format(cf["range"], {"type": "3_color_scale", "min_color": lo, "mid_color": mid,
                                                    "max_color": hi})
            else:
                raise Unsupported(f"conditional format {cf['type']}")
        pr = sh.get("print")
        if pr:
            if pr.get("orientation") == "landscape":
                ws.set_landscape()
            else:
                ws.set_portrait()
            if pr.get("paper"):
                ws.set_paper(pr["paper"])
            if pr.get("fit_width"):
                ws.fit_to_pages(1, 0)
            if pr.get("repeat_rows"):
                ws.repeat_rows(pr["repeat_rows"][0] - 1, pr["repeat_rows"][1] - 1)
            if pr.get("margins"):
                m = pr["margins"]
                ws.set_margins(m["left"], m["right"], m["top"], m["bottom"])
            if pr.get("header"):
                ws.set_header(pr["header"])
            if pr.get("footer"):
                ws.set_footer(pr["footer"])
            if pr.get("area"):
                ws.print_area(pr["area"])
            if pr.get("h_breaks"):
                ws.set_h_pagebreaks(pr["h_breaks"])
            if pr.get("v_breaks"):
                ws.set_v_pagebreaks(pr["v_breaks"])
    wb.close()


def openpyxl_write(case: dict, out: Path) -> None:
    from openpyxl import Workbook
    from openpyxl.comments import Comment
    from openpyxl.formatting.rule import CellIsRule, ColorScaleRule
    from openpyxl.styles import Alignment, Border, Font, PatternFill, Side
    from openpyxl.workbook.defined_name import DefinedName
    from openpyxl.worksheet.datavalidation import DataValidation
    from openpyxl.worksheet.hyperlink import Hyperlink
    from openpyxl.worksheet.pagebreak import Break
    from openpyxl.worksheet.table import Table, TableStyleInfo

    wb = Workbook()
    wb.remove(wb.active)
    for nm in case.get("names", []):
        wb.defined_names[nm["name"]] = DefinedName(nm["name"], attr_text=nm["ref"].lstrip("="))
    for sh in case["sheets"]:
        ws = wb.create_sheet(sh["name"])
        if sh.get("rtl"):
            ws.sheet_view.rightToLeft = True
        for i, col in enumerate(sh.get("cols", [])):
            if "width" in col:
                ws.column_dimensions[_col(i)].width = col["width"]
        for i in sh.get("hidden_cols", []):
            ws.column_dimensions[_col(i)].hidden = True
        for row, h in sh.get("row_heights", {}).items():
            ws.row_dimensions[int(row)].height = h
        for row in sh.get("hidden_rows", []):
            ws.row_dimensions[row].hidden = True
        for g in sh.get("outline_rows", []):
            for r in range(g["from"], g["to"] + 1):
                ws.row_dimensions[r].outlineLevel = g["level"]
                ws.row_dimensions[r].hidden = bool(g.get("hidden"))
            if g.get("collapsed"):
                ws.row_dimensions[g["to"] + 1].collapsed = True
        for r, row in enumerate(sh["rows"]):
            for c, cell in enumerate(row):
                x = ws.cell(row=r + 1, column=c + 1)
                v = cell.get("v")
                if "f" in cell:
                    x.value = "=" + cell["f"]  # openpyxl cannot store a cached result
                elif cell.get("t") == "date":
                    x.value = dt.datetime.fromisoformat(v)
                elif isinstance(v, str) and v.startswith("="):
                    x.value = v
                    x.data_type = "s"
                else:
                    x.value = v
                st = style_of(cell)
                if st.get("num_format"):
                    x.number_format = st["num_format"]
                fo = st.get("font", {})
                if fo:
                    x.font = Font(bold=fo.get("bold"), italic=fo.get("italic"), strike=fo.get("strike"),
                                  underline=fo.get("underline"), size=fo.get("size"), name=fo.get("name"),
                                  color=fo.get("color"))
                if st.get("fill"):
                    x.fill = PatternFill("solid", fgColor=st["fill"], bgColor=st["fill"])
                if st.get("border"):
                    sides = {s: Side(style=b["style"], color=b.get("color"))
                             for s, b in border_sides(st["border"]).items()}
                    x.border = Border(**sides)
                al = st.get("align", {})
                wrap = bool(al.get("wrap")) or (isinstance(v, str) and "\n" in v)
                if al or wrap:
                    rot = al.get("rotation")
                    x.alignment = Alignment(
                        horizontal={"center_across": "centerContinuous"}.get(al.get("h"), al.get("h")),
                        vertical={"middle": "center"}.get(al.get("v"), al.get("v")), wrap_text=wrap or None,
                        indent=al.get("indent", 0), shrink_to_fit=al.get("shrink"),
                        text_rotation=255 if rot == "stacked" else (rot or 0),
                        readingOrder=2 if al.get("rtl") else 0)
                link = cell.get("link")
                if link:
                    if "url" in link:
                        x.hyperlink = link["url"]
                    else:
                        x.hyperlink = Hyperlink(ref=x.coordinate, location=f"'{link['sheet']}'!{link['cell']}", display=v)
                if cell.get("comment"):
                    x.comment = Comment(cell["comment"], "author")
        for m in sh.get("merges", []):
            ws.merge_cells(m)
        if "freeze" in sh:
            r, c = sh["freeze"]
            ws.freeze_panes = f"{_col(c)}{r + 1}"
        for t in sh.get("tables", []):
            tab = Table(displayName=t.get("name") or "Table1", ref=t["range"])
            tab.tableStyleInfo = TableStyleInfo(name=t.get("style", "Table Style Medium 9").replace(" ", ""),
                                                showRowStripes=True)
            ws.add_table(tab)
        if sh.get("autofilter"):
            ws.auto_filter.ref = sh["autofilter"]
        for v in sh.get("validations", []):
            if v["type"] == "list":
                dv = DataValidation(type="list", formula1='"' + ",".join(v["source"]) + '"', allow_blank=True)
            else:
                dv = DataValidation(type="whole", operator="between", formula1=str(v["min"]), formula2=str(v["max"]))
            if v.get("error"):
                dv.error, dv.errorTitle, dv.showErrorMessage = v["error"], "Invalid", True
            ws.add_data_validation(dv)
            dv.add(v["range"])
        for cf in sh.get("cond_formats", []):
            if cf["type"] == "cell":
                ops = {">": "greaterThan", "<": "lessThan", ">=": "greaterThanOrEqual", "<=": "lessThanOrEqual",
                       "==": "equal"}
                ws.conditional_formatting.add(cf["range"], CellIsRule(
                    operator=ops[cf["op"]], formula=[str(cf["value"])],
                    font=Font(color=cf.get("font_color"), bold=cf.get("bold")),
                    fill=PatternFill("solid", bgColor=cf["fill"]) if cf.get("fill") else None))
            elif cf["type"] == "color_scale":
                lo, mid, hi = cf["colors"]
                ws.conditional_formatting.add(cf["range"], ColorScaleRule(
                    start_type="min", start_color=lo, mid_type="percentile", mid_value=50, mid_color=mid,
                    end_type="max", end_color=hi))
            else:
                raise Unsupported(f"conditional format {cf['type']}")
        pr = sh.get("print")
        if pr:
            ws.page_setup.orientation = pr.get("orientation", "portrait")
            if pr.get("paper"):
                ws.page_setup.paperSize = pr["paper"]
            if pr.get("fit_width"):
                ws.sheet_properties.pageSetUpPr = __import__("openpyxl").worksheet.properties.PageSetupProperties(
                    fitToPage=True)
                ws.page_setup.fitToWidth, ws.page_setup.fitToHeight = 1, 0
            if pr.get("repeat_rows"):
                ws.print_title_rows = f"{pr['repeat_rows'][0]}:{pr['repeat_rows'][1]}"
            if pr.get("margins"):
                for k, v in pr["margins"].items():
                    setattr(ws.page_margins, k, v)
            if pr.get("header"):
                raise Unsupported("header/footer codes (openpyxl takes parts, not Excel's &-codes)")
            if pr.get("area"):
                ws.print_area = pr["area"]
            for r in pr.get("h_breaks", []):
                ws.row_breaks.append(Break(id=r))
            for c in pr.get("v_breaks", []):
                ws.col_breaks.append(Break(id=c))
    wb.save(out)


def python_docx_write(case: dict, out: Path) -> list[str]:
    """python-docx through its public API only, as most people write Word files. Features it has no API for
    (right to left, fields, footnotes, hyperlinks, ...) are left out and returned as unsupported, so the checks
    show the gap instead of hiding it behind raw XML."""
    import docx
    from docx.enum.section import WD_ORIENT
    from docx.enum.style import WD_STYLE_TYPE
    from docx.enum.text import WD_ALIGN_PARAGRAPH, WD_BREAK, WD_COLOR_INDEX
    from docx.shared import Inches, Mm, Pt, RGBColor

    missing: list[str] = []

    def miss(what):
        if what not in missing:
            missing.append(what)

    d = docx.Document()
    if case.get("rtl"):
        miss("right-to-left document")
    for st in case.get("styles", []):
        kind = WD_STYLE_TYPE.PARAGRAPH if st.get("type", "paragraph") == "paragraph" else WD_STYLE_TYPE.CHARACTER
        style = d.styles.add_style(st["name"], kind)
        if st.get("based_on"):
            style.base_style = d.styles[st["based_on"]]
        f = style.font
        f.name = st.get("font")
        f.size = Pt(st["size"]) if st.get("size") else None
        f.italic = st.get("italic")
        f.bold = st.get("bold")
        if st.get("color"):
            f.color.rgb = RGBColor.from_string(st["color"])
        if st.get("space_after") is not None:
            style.paragraph_format.space_after = Pt(st["space_after"])
        if style.style_id != st["id"]:
            style.element.set(docx.oxml.ns.qn("w:styleId"), st["id"])  # python-docx derives the id from the name
    style_names = {st["id"]: st["name"] for st in case.get("styles", [])}

    def runs(p, b):
        for run in b.get("runs") or [{"text": b.get("text", ""), "rtl": b.get("rtl")}]:
            if run.get("link"):
                miss("hyperlinks")
            if run.get("footnote"):
                miss("footnotes")
            if run.get("endnote"):
                miss("endnotes")
            if run.get("field") or "text" not in run:
                miss("fields, tabs, breaks and symbols")
                continue
            if run.get("rtl"):
                miss("right-to-left runs")
            r = p.add_run(run["text"], style=style_names.get(run.get("style"), run.get("style")))
            f = r.font
            for attr in ("bold", "italic", "underline", "strike", "small_caps", "superscript", "subscript"):
                if run.get(attr) is not None:  # setting None would clear a shared property (sub/superscript)
                    try:
                        setattr(f, attr, run[attr])
                    except (ValueError, KeyError):
                        miss(f"{attr} value {run[attr]!r}")
            if run.get("color"):
                f.color.rgb = RGBColor.from_string(run["color"])
            if run.get("highlight"):
                f.highlight_color = getattr(WD_COLOR_INDEX, run["highlight"].upper())
            if run.get("size"):
                f.size = Pt(run["size"])
            if run.get("font"):
                f.name = run["font"]

    def para_format(p, b):
        pf = p.paragraph_format
        if b.get("align"):
            al = {"left": WD_ALIGN_PARAGRAPH.LEFT, "center": WD_ALIGN_PARAGRAPH.CENTER,
                  "right": WD_ALIGN_PARAGRAPH.RIGHT, "justify": WD_ALIGN_PARAGRAPH.JUSTIFY,
                  "distribute": WD_ALIGN_PARAGRAPH.DISTRIBUTE}.get(b["align"])
            if al is None:
                miss(f"alignment {b['align']}")
            else:
                p.alignment = al
        if b.get("space_before") is not None:
            pf.space_before = Pt(b["space_before"])
        if b.get("space_after") is not None:
            pf.space_after = Pt(b["space_after"])
        if b.get("line_spacing"):
            pf.line_spacing = b["line_spacing"]
        if b.get("indent_left") is not None:
            pf.left_indent = Inches(b["indent_left"])
        if b.get("indent_first") is not None:
            pf.first_line_indent = Inches(b["indent_first"])
        if b.get("indent_hanging") is not None:
            pf.first_line_indent = Inches(-b["indent_hanging"])
        pf.keep_with_next = b.get("keep_with_next")
        pf.page_break_before = b.get("page_break_before")
        if b.get("rtl"):
            miss("right-to-left paragraphs")
        if b.get("bookmark"):
            miss("bookmarks")

    def blocks(items):
        for b in items:
            t = b["type"]
            if t == "heading":
                p = d.add_heading(level=b["level"])
                runs(p, b)
                para_format(p, b)
            elif t == "paragraph":
                p = d.add_paragraph(style=style_names.get(b.get("style"), b.get("style")))
                runs(p, b)
                para_format(p, b)
            elif t == "list_item":
                if b.get("num_format"):
                    miss(f"list numbering format {b['num_format']}")
                if b.get("level", 0) > 0:
                    miss("list levels (python-docx uses separate 'List Number 2' styles, not levels)")
                base = "List Number" if b.get("ordered") else "List Bullet"
                p = d.add_paragraph(style=base if b.get("level", 0) == 0 else f"{base} {b['level'] + 1}")
                runs(p, b)
                para_format(p, b)
            elif t == "table":
                rows = b["rows"]
                tbl = d.add_table(rows=len(rows), cols=max(len(r) for r in rows))
                tbl.style = "Table Grid"
                for i, row in enumerate(rows):
                    for j, v in enumerate(row):
                        tbl.cell(i, j).text = v
                for m in b.get("merges", []):
                    c = tbl.cell(*m["from"]).merge(tbl.cell(*m["to"]))
                    c.text = m["text"]
                for j, w in enumerate(b.get("widths", [])):
                    for row in tbl.rows:
                        row.cells[j].width = Inches(w)
                for key, al in b.get("cell_align", {}).items():
                    i, j = map(int, key.split(","))
                    for p in tbl.cell(i, j).paragraphs:
                        p.alignment = {"center": WD_ALIGN_PARAGRAPH.CENTER, "right": WD_ALIGN_PARAGRAPH.RIGHT}[al]
                if b.get("repeat_header"):
                    miss("repeated table header row")
                if b.get("header_shading"):
                    miss("cell shading")
                if b.get("rtl"):
                    miss("right-to-left tables")
            elif t == "page_break":
                d.add_paragraph().add_run().add_break(WD_BREAK.PAGE)
            elif t == "image":
                try:
                    d.add_picture(str(CASES / b["src"]), width=Inches(b["width_in"]))
                except Exception:  # noqa: BLE001 - python-docx cannot read SVG
                    miss("SVG pictures")
                if b.get("alt"):
                    miss("picture alternative text")
            elif t == "toc":
                miss("table of contents field")
            else:
                miss(f"block type {t}")

    sizes = {"A4": (Mm(210), Mm(297)), "Letter": (Inches(8.5), Inches(11))}
    sections = case.get("sections") or [{"blocks": case.get("blocks", [])}]
    for k, sec in enumerate(sections):
        s = d.sections[0] if k == 0 else d.add_section()
        if sec.get("page"):
            w, h = sizes[sec["page"]]
            if sec.get("orientation") == "landscape":
                s.orientation, s.page_width, s.page_height = WD_ORIENT.LANDSCAPE, h, w
            else:
                s.page_width, s.page_height = w, h
        for side, v in (sec.get("margins") or {}).items():
            setattr(s, f"{side}_margin", Inches(v))
        if sec.get("columns"):
            miss("text columns")
        blocks(sec.get("blocks", []))

    s0 = d.sections[0]
    hdr, ftr = case.get("headers", {}), case.get("footers", {})
    if "first" in hdr or "first" in ftr:
        s0.different_first_page_header_footer = True
    for which, part in (("default", s0.header), ("first", s0.first_page_header)):
        if which in hdr:
            p = part.paragraphs[0]
            runs(p, {"text": hdr[which]} if isinstance(hdr[which], str) else {"runs": hdr[which]})
    for which, part in (("default", s0.footer), ("first", s0.first_page_footer)):
        if which in ftr:
            p = part.paragraphs[0]
            runs(p, {"text": ftr[which]} if isinstance(ftr[which], str) else {"runs": ftr[which]})
    for k, v in (case.get("properties") or {}).items():
        setattr(d.core_properties, k, v)
    d.save(out)
    return missing


def stdlib_csv_write(case: dict, out: Path) -> None:
    """Python's csv module with a UTF-8 byte order mark, which Excel needs to read UTF-8."""
    with open(out, "w", newline="", encoding="utf-8-sig") as f:
        csv.writer(f).writerows(case["rows"])


def _a1(ref: str) -> tuple[int, int]:
    col = "".join(ch for ch in ref if ch.isalpha())
    row = int("".join(ch for ch in ref if ch.isdigit()))
    c = 0
    for ch in col:
        c = c * 26 + ord(ch.upper()) - 64
    return row - 1, c - 1


def _col(i: int) -> str:
    s = ""
    i += 1
    while i:
        i, r = divmod(i - 1, 26)
        s = chr(65 + r) + s
    return s


BUILTIN = {
    "xlsx": {"xlsxwriter": xlsxwriter_write, "openpyxl": openpyxl_write},
    "docx": {"python-docx": python_docx_write},
    "csv": {"python-csv": stdlib_csv_write},
}


def fill_adapter(case: dict, out: Path) -> None:
    """Make the template with `fetlar write`, fill it with `fetlar fill`."""
    tdir = out.with_name(out.name + ".tpl")
    tdir.mkdir(exist_ok=True)
    body = json.loads(json.dumps(case["template"]))
    ext = case["kind"]
    tjson, tpl, data = tdir / "template.json", tdir / f"template.{ext}", tdir / "data.json"
    tjson.write_text(json.dumps(body, ensure_ascii=False))
    data.write_text(json.dumps(case["data"], ensure_ascii=False))
    pics = ["--images", str(CASES)]
    run = lambda cmd: subprocess.run(cmd, capture_output=True, text=True, timeout=600)  # noqa: E731
    p = run([FETLAR, "write", str(tjson), "-o", str(tpl)])
    if p.returncode != 0:
        raise RuntimeError("template: " + p.stderr.strip()[:300])
    cmd = [FETLAR, "fill", str(tpl), str(data), "--today", "2026-03-01", *pics]
    if case.get("each"):
        folder = out.with_name(out.name + ".letters")
        shutil.rmtree(folder, ignore_errors=True)
        p = run(cmd + ["--each", case["each"]["path"], "--name", case["each"]["name"], "-o", str(folder)])
        if p.returncode != 0:
            raise RuntimeError(p.stderr.strip()[:300] or f"exit {p.returncode}")
        files = sorted(folder.glob(f"*.{ext}"))
        shutil.copy(files[len(files) // 2], out)  # Office and the validator look at one of them
        return
    p = run(cmd + ["-o", str(out)])
    if p.returncode == 3:
        raise Unsupported(p.stderr.strip()[:300])
    if p.returncode != 0:
        raise RuntimeError(p.stderr.strip()[:300] or f"exit {p.returncode}")


FILL = {"docx": {"fetlar-fill": fill_adapter}, "xlsx": {"fetlar-fill": fill_adapter}}


def command_adapter(template: str):
    """A writer run as a command: `{case}` is the case JSON path, `{out}` the file to write."""

    def run(case: dict, out: Path) -> None:
        # The writer gets the case as the Python adapters see it: placeholders such as LONG_TEXT_<n> expanded.
        expanded = out.with_name(out.name + ".case.json")
        body = {k: v for k, v in case.items() if k != "name"}
        def absolute(node):  # the case is read from another folder: picture paths must not depend on it
            if isinstance(node, dict):
                for key in ("src", "fallback"):
                    if isinstance(node.get(key), str) and not Path(node[key]).is_absolute():
                        node[key] = str(CASES / node[key])
                for v in node.values():
                    absolute(v)
            elif isinstance(node, list):
                for v in node:
                    absolute(v)

        absolute(body)
        expanded.write_text(json.dumps(body, ensure_ascii=False))
        cmd = template.format(case=shlex.quote(str(expanded)), out=shlex.quote(str(out)))
        p = subprocess.run(cmd, shell=True, capture_output=True, text=True, timeout=600)
        if p.returncode == 3:
            raise Unsupported(p.stderr.strip()[:300])
        if p.returncode != 0:
            raise RuntimeError(p.stderr.strip()[:300] or f"exit {p.returncode}")

    return run


# ---------------------------------------------------------------------------------------------- checks


def check_each(case: dict, folder: Path) -> list[str]:
    """Mail merge: every letter exists and its first paragraph is the one made from its own record."""
    ext = case["kind"]
    people = case["data"][case["each"]["path"]]
    files = sorted(folder.glob(f"*.{ext}"))
    if len(files) != len(people):
        return [f"{len(files)} files for {len(people)} records"]
    out = folder.with_name(folder.name + ".read")
    shutil.rmtree(out, ignore_errors=True)
    p = subprocess.run([FETLAR, "-t", "json", str(folder), "-o", str(out)], capture_output=True, text=True, timeout=600)
    if p.returncode != 0:
        return [f"reading the letters failed: {p.stderr.strip()[:200]}"]
    problems = []
    for rec in people:
        stem = case["each"]["name"].format(**rec)
        try:
            doc = json.loads((out / f"{stem}.json").read_text())
        except OSError:
            problems.append(f"{stem}: not read")
            continue
        paras = [b["text"] for b in doc["pages"][0]["blocks"] if b["type"] == "paragraph"]
        want = case["each_expect"].format(**rec)
        if want not in paras:
            problems.append(f"{stem}: expected {want!r}, got {paras[:2]!r}")
    return problems[:8]


def check_package(path: Path) -> list[str]:
    from lxml import etree

    problems = []
    try:
        z = zipfile.ZipFile(path)
    except zipfile.BadZipFile as e:
        return [f"not a zip: {e}"]
    names = set(z.namelist())
    if "[Content_Types].xml" not in names:
        problems.append("no [Content_Types].xml")
    for n in sorted(names):
        if n.endswith((".xml", ".rels")):
            try:
                etree.fromstring(z.read(n))
            except etree.XMLSyntaxError as e:
                problems.append(f"{n}: malformed XML: {e}")
        if n.endswith(".rels"):
            base = n.replace("_rels/", "").removesuffix(".rels")
            folder = base.rsplit("/", 1)[0] if "/" in base else ""
            try:
                root = etree.fromstring(z.read(n))
            except etree.XMLSyntaxError:
                continue
            for rel in root.findall("rel:Relationship", NS):
                if rel.get("TargetMode") == "External":
                    continue
                t = rel.get("Target", "")
                full = t.lstrip("/") if t.startswith("/") else os.path.normpath(f"{folder}/{t}" if folder else t)
                if full not in names:
                    problems.append(f"{n}: relationship target missing: {t}")
    return problems


def check_schema(path: Path) -> list[str]:
    if not VALIDATOR.exists():
        return ["validator not built (see README)"]
    env = dict(os.environ, DOTNET_ROOT=os.environ.get("DOTNET_ROOT", str(Path.home() / ".dotnet")))
    p = subprocess.run([str(VALIDATOR), str(path)], capture_output=True, text=True, env=env, timeout=300)
    out = [json.loads(line) for line in p.stdout.splitlines() if line.startswith("{")]
    if not out:
        return [f"validator failed: {p.stderr.strip()[:200]}"]
    return [f"{e['part']} {e['path']}: {e['description'][:200]}" for e in out[0]["errors"]]


def office_copy(path: Path, kind: str) -> tuple[Path | None, str]:
    copy = path.with_name(path.stem + ".office." + ("docx" if kind == "docx" else "xlsx"))
    copy.unlink(missing_ok=True)
    p = subprocess.run([str(HERE / "office.sh"), str(path), str(copy)], capture_output=True, text=True, timeout=400)
    msg = {0: "ok", 3: "refused (needs repair)", 4: "timed out"}.get(p.returncode, f"error {p.returncode}")
    if p.returncode != 0:
        msg += f": {p.stderr.strip()[:200]}"
    return (copy if p.returncode == 0 else None), msg


def fetlar_json(path: Path) -> dict:
    p = subprocess.run([FETLAR, "-t", "json", str(path)], capture_output=True, text=True, timeout=300)
    if p.returncode != 0:
        raise RuntimeError(p.stderr.strip()[:200])
    return json.loads(p.stdout)


def rows_of_page(page: dict) -> list[list[str]]:
    rows = []
    for b in page["blocks"]:
        if b["type"] == "heading" and b.get("text") == page.get("title"):
            continue  # the sheet name, which Fetlar prints as a heading
        if b.get("rows"):
            rows.extend(b["rows"])
        elif b.get("text"):
            rows.append([b["text"]])
    rows = [[c for c in r if c != ""] for r in rows]
    return [r for r in rows if r]


def expected_xlsx(case: dict, key: str = "expect") -> dict[str, list[list[str]]]:
    return {k: [[c for c in r if c != ""] for r in v] for k, v in case[key].items()}


def got_xlsx(doc: dict) -> dict[str, list[list[str]]]:
    return {p.get("title") or "": rows_of_page(p) for p in doc["pages"]}


def docx_items(blocks: list[dict]) -> list[tuple]:
    """What a reader should get from a Word document, block by block."""
    items = []
    for b in blocks:
        t = b["type"]
        text = b.get("text") if "runs" not in b else "".join(r.get("text", "") for r in b["runs"])
        text = b.get("read_as", text)
        if t == "heading":
            items.append(("heading", b.get("level"), text))
        elif t == "list_item":
            items.append(("list_item", b.get("level", 0), bool(b.get("ordered")), text))
        elif t == "table":
            items.append(("table", tuple(tuple(r) for r in b.get("read_as", b["rows"]))))
            for extra in b.get("read_also", []):  # tables nested in this one: the reader lists them after it
                items.append(("table", tuple(tuple(r) for r in extra)))
        elif t == "paragraph":
            if text:
                items.append((t, text))
        elif t == "toc":  # the cached entries, as a reader shows them: "heading<tab>page"
            items += [("paragraph", e) for e in b.get("read_as", [])]
    return items


FURNITURE = ("header", "footer", "footnote", "endnote")


def furniture_expected(case: dict) -> list[tuple]:
    """Headers, footers and notes a reader should find, as (type, text)."""
    out = []
    for holder in [case, *case.get("sections", [])]:  # the case, and each section that has its own
        for kind, key in (("header", "headers"), ("footer", "footers")):
            for v in (holder.get(key) or {}).values():
                if isinstance(v, dict):  # blocks: each paragraph is one line of the header or footer
                    out += [(kind, b["text"]) for b in v.get("blocks", []) if b.get("type") == "paragraph" and b.get("text")]
                    continue
                text = v if isinstance(v, str) else "".join(r.get("text", "") for r in v)
                out.append((kind, text))
    body = [b for sec in case.get("sections", []) for b in sec.get("blocks", [])] or case.get("blocks", [])
    for b in body:
        for r in b.get("runs") or []:
            for kind in ("footnote", "endnote"):
                if r.get(kind):
                    out.append((kind, r[kind]))
    return out


def norm_furniture(items: list[tuple]) -> list[tuple]:
    """Page numbers and spacing differ between a fresh file and one Word has laid out: ignore them."""
    import re

    return sorted((("footnote" if k == "endnote" else k), re.sub(r"\s+", " ", re.sub(r"\d+", "", t)).strip())
                  for k, t in items)


def compare(expected: list, got: list) -> tuple[float, list[str]]:
    sm = difflib.SequenceMatcher(a=[repr(x) for x in expected], b=[repr(x) for x in got], autojunk=False)
    matched = sum(m.size for m in sm.get_matching_blocks())
    total = len(expected) + len(got)
    diffs = []
    for op, a1, a2, b1, b2 in sm.get_opcodes():
        if op != "equal":
            diffs.append(f"{op}: expected {expected[a1:a2]!r:.200} got {got[b1:b2]!r:.200}")
    # Missing and extra items both count against the score.
    return (2 * matched / total if total else 1.0), diffs[:8]


def check_content(case: dict, path: Path, office: bool = False) -> tuple[float, list[str]]:
    kind = case["kind"]
    doc = fetlar_json(path)
    if kind in ("xlsx", "csv"):
        exp = (expected_xlsx(case, "expect_raw" if case.get("expect_raw") and not office else "expect") if kind == "xlsx" else None) or {None: case.get("excel_shows") or case["rows"]}
        got = got_xlsx(doc)
        if kind == "csv":  # Excel names the sheet after the file
            got = {None: next(iter(got.values()), [])}
        total, score, diffs = 0, 0.0, []
        for name, rows in exp.items():
            s, d = compare(rows, got.get(name, []))
            if name not in got:
                d = [f"sheet {name!r} missing; sheets: {list(got)}"]
            total += len(rows)
            score += s * len(rows)
            diffs += [f"[{name}] {x}" if name else x for x in d]
        return (score / total if total else 1.0), diffs
    body = [b for sec in case.get("sections", []) for b in sec.get("blocks", [])] or case.get("blocks", [])
    exp = docx_items(body) + [("furniture", tuple(norm_furniture(furniture_expected(case))))]
    got = []
    furniture = []
    for b in doc["pages"][0]["blocks"] if doc["pages"] else []:
        t = b["type"]
        if t == "heading":
            got.append(("heading", b.get("level"), b["text"]))
        elif t == "list_item":
            got.append(("list_item", b.get("level", 0), bool(b.get("ordered")), b["text"]))
        elif t == "table":
            got.append(("table", tuple(tuple(r) for r in b["rows"])))
        elif t in FURNITURE:
            furniture.append((t, b["text"]))
        elif t == "paragraph":
            got.append((t, b["text"]))
    got.append(("furniture", tuple(norm_furniture(furniture))))
    return compare(exp, got)


BUILTIN_NUMFMT = {0: "General", 1: "0", 2: "0.00", 3: "#,##0", 4: "#,##0.00", 9: "0%", 10: "0.00%", 11: "0.00E+00",
                  12: "# ?/?", 13: "# ??/??", 14: "mm-dd-yy", 15: "d-mmm-yy", 16: "d-mmm", 17: "mmm-yy",
                  18: "h:mm AM/PM", 19: "h:mm:ss AM/PM", 20: "h:mm", 21: "h:mm:ss", 22: "m/d/yy h:mm",
                  37: "#,##0_);(#,##0)", 38: "#,##0_);[Red](#,##0)", 39: "#,##0.00_);(#,##0.00)",
                  40: "#,##0.00_);[Red](#,##0.00)", 45: "mm:ss", 46: "[h]:mm:ss", 47: "mmss.0", 48: "##0.0E+0",
                  49: "@"}


def norm_numfmt(code: str) -> str:
    """A number format without the differences that do not change what is shown: Excel writes literal
    characters with a backslash (`yyyy\\-mm\\-dd`) and spells the Arabic locale as its hex code."""
    out, quoted, i = [], False, 0
    while i < len(code):
        ch = code[i]
        if ch == '"':
            quoted = not quoted
        if ch == "\\" and not quoted and i + 1 < len(code):
            i += 1
            ch = code[i]
        out.append(ch)
        i += 1
    return "".join(out).replace("[$-ar-SA]", "[$-401]")


def sheet_part(z: zipfile.ZipFile, name: str) -> str | None:
    """The part holding the sheet called `name`."""
    from lxml import etree

    wbk = etree.fromstring(z.read("xl/workbook.xml"))
    rels = etree.fromstring(z.read("xl/_rels/workbook.xml.rels"))
    for sh in wbk.xpath("//s:sheet", namespaces=NS):
        if sh.get("name") == name:
            rid = sh.get(f"{{{NS['r']}}}id")
            for rel in rels.findall("rel:Relationship", NS):
                if rel.get("Id") == rid:
                    t = rel.get("Target")
                    return t.lstrip("/") if t.startswith("/") else "xl/" + t
    return None


def resolved_style(z: zipfile.ZipFile, part: str, ref: str):
    """What the cell `ref` looks like once its style index is followed: a `<resolved>` element holding copies of the
    cell's xf (with its alignment), font, fill, border and number format, so an assertion survives a writer
    (or Excel) numbering its styles differently. None when the cell does not exist."""
    import copy

    from lxml import etree

    sheet = etree.fromstring(z.read(part))
    cells = sheet.xpath(f"//s:c[@r='{ref}']", namespaces=NS)
    if not cells:
        return None
    styles = etree.fromstring(z.read("xl/styles.xml"))
    xfs = styles.xpath("//s:cellXfs/s:xf", namespaces=NS)
    xf = xfs[int(cells[0].get("s", 0))] if xfs else None
    root = etree.Element(f"{{{NS['s']}}}resolved", nsmap={"s": NS["s"]})
    if xf is None:
        return root
    root.append(copy.deepcopy(xf))
    for tag, coll, attr in (("font", "fonts", "fontId"), ("fill", "fills", "fillId"), ("border", "borders", "borderId")):
        items = styles.xpath(f"//s:{coll}/s:{tag}", namespaces=NS)
        i = int(xf.get(attr, 0))
        if i < len(items):
            root.append(copy.deepcopy(items[i]))
    nid = int(xf.get("numFmtId", 0))
    custom = styles.xpath(f"//s:numFmts/s:numFmt[@numFmtId='{nid}']", namespaces=NS)
    code = custom[0].get("formatCode") if custom else BUILTIN_NUMFMT.get(nid, "")
    etree.SubElement(root, f"{{{NS['s']}}}numFmt", numFmtId=str(nid), formatCode=norm_numfmt(code))
    return root


def check_features(case: dict, path: Path) -> list[str]:
    """`asserts`: [{"part": "word/document.xml", "xpath": "//w:bidi", "min": 1, "about": "..."}]. The part may
    be a glob (`xl/worksheets/*.xml`); counts add up over matching parts. In a workbook, `sheet` (a sheet name)
    picks that sheet's part instead of `part`; with `cell` as well, the xpath runs on that cell's resolved style
    (see resolved_style)."""
    from fnmatch import fnmatch

    from lxml import etree

    z = zipfile.ZipFile(path)
    failed = []

    def count(r):
        return int(r) if isinstance(r, float) else (len(r) if isinstance(r, list) else int(bool(r)))

    for a in case.get("asserts", []):
        if a.get("csv"):
            continue
        n = 0
        if a.get("sheet"):
            part = sheet_part(z, a["sheet"])
            if part and part in z.namelist():
                if a.get("cell"):
                    root = resolved_style(z, part, a["cell"])
                    n = count(root.xpath(a["xpath"], namespaces=NS)) if root is not None else 0
                else:
                    n = count(etree.fromstring(z.read(part)).xpath(a["xpath"], namespaces=NS))
        else:
            for name in z.namelist():
                if fnmatch(name, a["part"]) and a.get("binary"):
                    n += 1
                elif fnmatch(name, a["part"]):
                    n += count(etree.fromstring(z.read(name)).xpath(a["xpath"], namespaces=NS))
        lo, hi = a.get("min", 1), a.get("max")
        if n < lo or (hi is not None and n > hi):
            where = f"{a['sheet']}!{a['cell']}: " if a.get("cell") else ""
            failed.append(f"{where}{a.get('about', a['xpath'])}: found {n}")
    return failed


# ---------------------------------------------------------------------------------------------- main


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--only", help="cases whose name contains this")
    ap.add_argument("--adapters", help="comma list of adapters to run (default: all for each kind)")
    ap.add_argument("--writer", action="append", default=[],
                    help="extra writer as NAME=COMMAND with {case} and {out}; kinds from --writer-kinds")
    ap.add_argument("--writer-kinds", default="xlsx,docx,csv")
    ap.add_argument("--no-office", action="store_true", help="skip Microsoft Office (no open or re-save checks)")
    args = ap.parse_args()

    adapters = {k: dict(v) for k, v in BUILTIN.items()}
    for w in args.writer:
        name, cmd = w.split("=", 1)
        kinds = args.writer_kinds
        if "@" in name:  # NAME@xlsx,docx=COMMAND limits the writer to those kinds
            name, kinds = name.split("@", 1)
        for k in kinds.split(","):
            adapters[k][name] = command_adapter(cmd)
    pick = set(args.adapters.split(",")) if args.adapters else None

    results = []
    for case in load_cases(args.only):
        kind = case["kind"]
        for name, fn in (FILL[kind] if case.get("fill") else adapters[kind]).items():
            if pick and name not in pick:
                continue
            folder = OUT / name
            folder.mkdir(parents=True, exist_ok=True)
            path = folder / f"{case['name']}.{kind}"
            r = {"case": case["name"], "kind": kind, "adapter": name, "file": str(path)}
            t0 = time.perf_counter()
            try:
                path.unlink(missing_ok=True)
                missing = fn(case, path)
                r["write_ms"] = round((time.perf_counter() - t0) * 1000, 1)
                if missing:
                    r["unsupported"] = missing
            except Unsupported as e:
                r["status"] = "unsupported"
                r["note"] = str(e)
                results.append(r)
                print(line(r), flush=True)
                continue
            except Exception as e:  # noqa: BLE001 - a writer crash is a result, not a harness error
                r["status"] = "write failed"
                r["note"] = f"{type(e).__name__}: {e}"[:300]
                results.append(r)
                print(line(r) + f"  ({r['note'][:90]})", flush=True)
                continue
            if kind != "csv":
                r["package"] = check_package(path)
                r["schema"] = check_schema(path)
                r["features"] = check_features(case, path)
            try:
                r["content"], r["content_diffs"] = check_content(case, path) if kind != "csv" else (None, [])
            except Exception as e:  # noqa: BLE001
                r["content"], r["content_diffs"] = 0.0, [f"read failed: {e}"]
            if not args.no_office:
                copy, r["office"] = office_copy(path, kind)
                if copy:
                    try:
                        r["office_content"], r["office_content_diffs"] = check_content(case, copy, office=True)
                    except Exception as e:  # noqa: BLE001
                        r["office_content"], r["office_content_diffs"] = 0.0, [f"read failed: {e}"]
                    r["office_features"] = check_features(case, copy)
            if case.get("each"):
                r["each"] = check_each(case, path.with_name(path.name + ".letters"))
            r["status"] = verdict(r, case)
            results.append(r)
            print(line(r), flush=True)

    OUT.mkdir(exist_ok=True)
    (OUT / "report.json").write_text(json.dumps(results, ensure_ascii=False, indent=1))
    summary(results)
    return 0


def verdict(r: dict, case: dict) -> str:
    bad = []
    if r.get("package"):
        bad.append("package")
    if r.get("schema"):
        bad.append("schema")
    if r.get("office", "ok") != "ok":
        bad.append("office")
    if r.get("content") is not None and r["content"] < 1 and not case.get("informational"):
        bad.append("content")
    if r.get("office_content") is not None and r["office_content"] < 1 and not case.get("informational"):
        bad.append("office content")
    if r.get("each"):
        bad.append("mail merge")
    if r.get("features"):
        bad.append("features")
    if r.get("office_features"):
        bad.append("office features")
    if r.get("unsupported"):
        bad.insert(0, f"{len(r['unsupported'])} unsupported")
    return "pass" if not bad else "FAIL: " + ", ".join(bad)


def line(r: dict) -> str:
    def pct(x):
        return "-" if x is None else f"{x * 100:.0f}%"

    return (f"{r['adapter']:12s} {r['case']:24s} {r['status']:40s} content={pct(r.get('content'))} "
            f"office={r.get('office', '-')[:22]} office_content={pct(r.get('office_content'))} "
            f"schema_errors={len(r.get('schema') or [])} features_failed={len(r.get('features') or [])}"
            f"/{len(r.get('office_features') or [])}")


def summary(results: list[dict]) -> None:
    print("\nSummary (pass / cases):")
    by: dict[str, list] = {}
    for r in results:
        by.setdefault(r["adapter"], []).append(r)
    for name, rs in by.items():
        ok = sum(r["status"] == "pass" for r in rs)
        uns = sum(r["status"] == "unsupported" for r in rs)
        print(f"  {name:12s} {ok}/{len(rs)} pass" + (f", {uns} unsupported" if uns else ""))
    print(f"\nDetails: {OUT / 'report.json'}")


if __name__ == "__main__":
    sys.exit(main())
