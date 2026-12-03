# /// script
# requires-python = ">=3.11"
# dependencies = ["docxtpl", "python-docx", "lxml"]
# ///
"""Correctness probes for template filling: the same small templates, in each tool's syntax, filled with the
same data by Fetlar, docxtpl and docxtemplater, and the output read back with Fetlar and checked by the Open XML
validator. Prints a table (and writes out/fill-probe.json).

    uv run tools/writer-check/fill_probe.py
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
FETLAR = os.environ.get("FETLAR") or str(HERE.parent.parent / "target" / "release" / "fetlar")
VALIDATOR = HERE / "ooxml-validate" / "bin" / "out" / "OoxmlValidate"
NODE = HERE / "bench-adapters" / "node" / "case-fill.mjs"

TOOLS = ["fetlar", "docxtpl", "docxtpl+autoescape", "docxtemplater"]

# How each tool writes a variable, a loop over table rows, and a block.
SYN = {
    "fetlar": {"v": lambda n: "{{%s}}" % n, "split": ("{{na", "me}}"), "rowopen": "{{#rows}}", "rowclose": "{{/rows}}", "item": lambda n: "{{%s}}" % n},
    "docxtpl": {"v": lambda n: "{{ %s }}" % n, "split": ("{{ na", "me }}"), "rowopen": "{%tr for r in rows %}", "rowclose": "{%tr endfor %}", "item": lambda n: "{{ r.%s }}" % n},
    "docxtemplater": {"v": lambda n: "{%s}" % n, "split": ("{na", "me}"), "rowopen": "{#rows}", "rowclose": "{/rows}", "item": lambda n: "{%s}" % n},
}


def build(probe: str, tool: str, path: Path) -> None:
    from docx import Document
    from docx.shared import Pt

    s = SYN[tool.split("+")[0]]
    d = Document()
    if probe == "vars":
        d.add_paragraph(f"A {s['v']('name')} and {s['v']('other')}.".replace("name", "name").replace("other", "other"))
    elif probe == "split":
        p = d.add_paragraph()
        p.add_run("Hello ")
        a, b = s["split"]
        r1 = p.add_run(a)
        r1.bold = True
        p.add_run(b).italic = True
        p.add_run("!")
    elif probe == "rows":
        t = d.add_table(rows=0, cols=2)
        t.add_row().cells[0].text, t.rows[0].cells[1].text = "Item", "Price"
        if tool.startswith("docxtpl"):
            t.add_row().cells[0].text = s["rowopen"]
            row = t.add_row().cells
            row[0].text, row[1].text = s["item"]("item"), s["item"]("price")
            t.add_row().cells[0].text = s["rowclose"]
        else:
            row = t.add_row().cells
            row[0].text = s["rowopen"] + s["item"]("item")
            row[1].text = s["item"]("price") + s["rowclose"]
    elif probe == "header":
        d.sections[0].header.paragraphs[0].text = f"Ref {s['v']('name')}"
        d.add_paragraph("body")
    elif probe == "inject":
        d.add_paragraph(f"X {s['v']('evil')} Y")
    elif probe == "rtl":
        p = d.add_paragraph()
        r = p.add_run(s["v"]("name"))
        r.bold = True
        r.font.size = Pt(14)
    d.save(path)


DATA = {
    "vars": {"name": "A & B <x>", "other": "ok"},
    "split": {"name": "Sara"},
    "rows": {"rows": [{"item": "Pen", "price": "1.50"}, {"item": "قلم", "price": "2.00"}, {"item": "Ink", "price": "3.25"}]},
    "header": {"name": "R-7"},
    "inject": {"evil": "</w:t></w:r><w:r><w:t>EVIL</w:t></w:r><w:r><w:t>"},
    "rtl": {"name": "محمد"},
}


def run_tool(tool: str, tpl: Path, data: Path, out: Path) -> str | None:
    if tool == "fetlar":
        p = subprocess.run([FETLAR, "fill", str(tpl), str(data), "-o", str(out)], capture_output=True, text=True)
        return None if p.returncode == 0 else (p.stderr.strip().splitlines() or ["failed"])[0][:100]
    if tool.startswith("docxtpl"):
        from docxtpl import DocxTemplate

        try:
            t = DocxTemplate(str(tpl))
            t.render(json.loads(data.read_text()), autoescape=tool.endswith("autoescape"))
            t.save(str(out))
        except Exception as e:  # noqa: BLE001
            return f"{type(e).__name__}: {e}"[:100]
        return None
    p = subprocess.run(["node", str(NODE), "report", str(tpl), str(data), str(out)], capture_output=True, text=True)
    return None if p.returncode == 0 else (p.stderr.strip().splitlines() or ["failed"])[-1][:100]


def text_of(path: Path) -> str:
    p = subprocess.run([FETLAR, "-t", "text", str(path)], capture_output=True, text=True)
    return p.stdout


def valid(path: Path) -> int:
    env = dict(os.environ, DOTNET_ROOT=os.environ.get("DOTNET_ROOT", str(Path.home() / ".dotnet")))
    p = subprocess.run([str(VALIDATOR), str(path)], capture_output=True, text=True, env=env)
    out = [json.loads(x) for x in p.stdout.splitlines() if x.startswith("{")]
    return len(out[0]["errors"]) if out else -1


CHECKS = {
    "vars": ("a placeholder, & < > escaped", lambda t, x: "A A & B <x> and ok." in t.replace("A A", "A") or "A & B <x> and ok." in t),
    "split": ("a placeholder split over runs", lambda t, x: "Hello Sara!" in t),
    "rows": ("a table row repeated per item", lambda t, x: all(k in t for k in ("Pen", "قلم", "Ink")) and "{" not in t),
    "header": ("a placeholder in the header", lambda t, x: "Ref R-7" in t),
    "inject": ("markup in a value stays text", lambda t, x: "X </w:t></w:r><w:r><w:t>EVIL</w:t></w:r><w:r><w:t> Y" in t),
    "rtl": ("an Arabic value gets Arabic bold and size", lambda t, x: "w:bCs" in x and "w:szCs" in x and "w:rtl" in x),
}


def main() -> int:
    tmp = Path(tempfile.mkdtemp(prefix="fill-probe-"))
    results = []
    for probe, (what, check) in CHECKS.items():
        row = {"probe": what}
        for tool in TOOLS:
            tpl, data, out = tmp / f"{probe}-{tool}-t.docx", tmp / f"{probe}-{tool}.json", tmp / f"{probe}-{tool}.docx"
            build(probe, tool, tpl)
            data.write_text(json.dumps(DATA[probe], ensure_ascii=False))
            err = run_tool(tool, tpl, data, out)
            if err or not out.exists():
                row[tool] = f"error: {err}"
                continue
            xml = zipfile.ZipFile(out).read("word/document.xml").decode()
            text = text_of(out) if probe != "header" else text_of(out)
            ok = check(text, xml)
            errors = valid(out)
            row[tool] = ("ok" if ok else "WRONG") + (f", {errors} validator errors" if errors else "")
        results.append(row)
    # What happens with a value that is missing.
    row = {"probe": "a missing value is reported"}
    for tool in TOOLS:
        tpl, data, out = tmp / f"miss-{tool}-t.docx", tmp / "miss.json", tmp / f"miss-{tool}.docx"
        build("vars", tool, tpl)
        data.write_text("{}")
        err = run_tool(tool, tpl, data, out)
        row[tool] = f"error: {err}" if err else "silent (output made)"
    results.append(row)
    w = max(len(r["probe"]) for r in results)
    print(f"{'probe':{w}s}  " + "  ".join(f"{t:34s}" for t in TOOLS))
    for r in results:
        print(f"{r['probe']:{w}s}  " + "  ".join(f"{str(r[t])[:34]:34s}" for t in TOOLS))
    (HERE / "out").mkdir(exist_ok=True)
    (HERE / "out" / "fill-probe.json").write_text(json.dumps(results, ensure_ascii=False, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
