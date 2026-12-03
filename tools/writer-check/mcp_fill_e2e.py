# /// script
# requires-python = ">=3.10"
# dependencies = ["mcp"]
# ///
"""End to end: fill a Word and an Excel template through `fetlar mcp` with a real MCP client, then validate
both outputs with the Open XML SDK validator (see README.md for building it).

    DOTNET_ROOT=~/.dotnet uv run tools/writer-check/mcp_fill_e2e.py [--fetlar target/release/fetlar]
"""
import argparse
import asyncio
import json
import os
import subprocess
import shutil
import tempfile
from pathlib import Path

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

HERE = Path(__file__).resolve().parent
VALIDATOR = HERE / "ooxml-validate" / "bin" / "out" / "OoxmlValidate"

LETTER = {
    "kind": "docx", "rtl": True,
    "blocks": [
        {"type": "heading", "level": 1, "text": "خطاب رسمي"},
        {"type": "paragraph", "text": "التاريخ: {{date | hijri:\"d mmmm yyyy\"}} هـ"},
        {"type": "paragraph", "text": "السيد/ {{name}} المحترم"},
        {"type": "paragraph", "text": "{{?vip}}نشكركم على ثقتكم.{{else}}أهلاً بكم.{{/vip}}"},
        {"type": "paragraph", "text": "{{#orders}}"},
        {"type": "paragraph", "text": "{{@number}}. {{item}}: {{amount | number:\"#,##0.00\"}} ر.س"},
        {"type": "paragraph", "text": "{{/orders}}"},
    ],
}
REPORT = {
    "kind": "xlsx",
    "sheets": [{"name": "Report", "rtl": True, "rows": [
        [{"v": "{{title}}", "bold": True}],
        ["الصنف", "الكمية", "السعر", "الإجمالي"],
        ["{{#items}}{{name}}", "{{qty}}", "{{price}}", {"f": "B3*C3", "v": 0}, "{{/items}}"],
        ["الإجمالي", None, None, {"f": "SUM(D3:D3)", "v": 0}],
    ]}],
}


def validate(path: Path) -> str:
    env = dict(os.environ, DOTNET_ROOT=os.environ.get("DOTNET_ROOT", str(Path.home() / ".dotnet")))
    p = subprocess.run([str(VALIDATOR), str(path)], capture_output=True, text=True, env=env, timeout=300)
    return (p.stdout + p.stderr).strip() or f"exit {p.returncode}"


async def main(fetlar: str) -> int:
    root = Path(tempfile.mkdtemp(prefix="fetlar-e2e-")).resolve()
    try:
        return await run(fetlar, root)
    finally:
        shutil.rmtree(root, ignore_errors=True)


async def run(fetlar: str, root: Path) -> int:
    params = StdioServerParameters(command=fetlar, args=["mcp"], cwd=str(root),
                                   env={"PATH": os.environ["PATH"], "FETLAR_MCP_WRITE_ROOTS": str(root)})
    failed = 0
    async with stdio_client(params) as (r, w):
        async with ClientSession(r, w) as s:
            await s.initialize()
            tools = [t.name for t in (await s.list_tools()).tools]
            assert "fill_office_template" in tools, tools
            doc = await s.call_tool("describe_write_format", {"kind": "template"})
            assert "{{#items}}" in doc.content[0].text

            async def call(name, args):
                res = await s.call_tool(name, args)
                return res.is_error, res.content[0].text

            for (tpl, content, data, out) in [
                ("letter.docx", LETTER, {"date": "2026-03-01", "name": "سارة", "vip": True,
                                         "orders": [{"item": "طابعة", "amount": 1250.5}, {"item": "حبر", "amount": 99}]}, "o.docx"),
                ("report.xlsx", REPORT, {"title": "تقرير", "items": [{"name": "قلم", "qty": 10, "price": 2.5},
                                                                     {"name": "دفتر", "qty": 3, "price": 12}]}, "o.xlsx"),
            ]:
                err, text = await call("write_office_file", {"path": tpl, "content": content})
                assert not err, text
                err, text = await call("fill_office_template", {"template": tpl, "data": data, "path": out})
                print(f"--- {tpl} -> {out}\n{text}\n")
                assert not err and "Warnings: none." in text, text
                verdict = validate(root / out)
                print(f"validator {out}: {verdict}")
                if not json.loads(verdict).get("ok"):
                    failed += 1
            err, text = await call("fill_office_template", {"template": "../x.docx", "data": {}, "path": "z.docx"})
            assert err, text
            err, text = await call("fill_office_template", {"template": "letter.docx", "data": {}, "path": "z.docx"})
            assert err and "no value for" in text, text
            print("refusals ok")
    print("OK" if not failed else f"{failed} validation failure(s)")
    return failed


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--fetlar", default=str(HERE.parent.parent / "target" / "release" / "fetlar"))
    raise SystemExit(asyncio.run(main(ap.parse_args().fetlar)))
