"""Build the fuzz seed corpus from the committed test fixtures (fictional content).

    uv run fuzz/seed_corpus.py [EXTRA_DIR ...]

Writes fuzz/corpus/<target>/ (ignored by git). Office files found under EXTRA_DIRs are added as extra
read_any seeds; use that for local files that must not be committed.
"""

import re
import struct
import sys
import zipfile
from hashlib import sha1
from pathlib import Path

ROOT = Path(__file__).resolve().parent
FIXTURES = ROOT.parent / "crates" / "fetlar" / "tests" / "fixtures"
CORPUS = ROOT / "corpus"

# Same order as SEED_FILES in fuzz/src/lib.rs: zip_part inputs start with an index into it.
SEEDS = [
    "docx-features.docx",
    "docx-features-lo.docx",
    "docx-form.docx",
    "docx-form-lo.docx",
    "docx-letter-ar.docx",
    "docx-letter-ar-lo.docx",
    "xlsx-features.xlsx",
    "xlsx-features-lo.xlsx",
    "pptx-features.pptx",
    "pptx-features-lo.pptx",
]

HTML = [
    b"<p>Hello <b>bold</b> and <i>italic</i></p>",
    b"<html><body><h1>Title</h1><ul><li>one</li><li>two<ol><li>nested</li></ol></li></ul></body></html>",
    b"<table><tr><th>A</th><th>B</th></tr><tr><td rowspan=2>1</td><td colspan=2>2</td></tr></table>",
    b"<div dir=rtl><p>&#1605;&#1585;&#1581;&#1576;&#1575; &amp; &lt;x&gt; &nbsp;</p><br><a href='#x'>link</a></div>",
    b"<pre>  keep\n  spaces</pre><blockquote><p>quote</p></blockquote><!-- c --><script>x</script>",
]

NUMFMT = [
    "0", "0.00", "#,##0", "#,##0.00", "0%", "0.00%", "0.00E+00", "# ?/?", "# ??/??", "@",
    "yyyy-mm-dd", "d-mmm-yy", "h:mm AM/PM", "[h]:mm:ss", "mm:ss.0", "dddd, mmmm d, yyyy",
    '"$"#,##0.00_);[Red]("$"#,##0.00)', "[Red]-0.00;0;\"zero\";@", "#,##0.00 [$€-407]",
    "[>=100]0;[<0]-0.0;0.00", "_(* #,##0_);_(* (#,##0);_(* \"-\"??_);_(@_)", "0.0,,\"M\"",
    "[$-F800]dddd\\,\\ mmmm\\ dd\\,\\ yyyy", "[DBNum1][$-804]General", "000-00-0000",
]
VALUES = [0.0, 1.0, -1.5, 0.125, 12345.678, 45000.75, -0.0001, 1e15, 2958465.9999, 60.0]

TEXT = [
    "plain ascii text",
    "بِسْمِ اللَّهِ ــ أإآىة ٠١٢",
    "ﻻ ﷲ ‏‫mixed‬⁦   tabs\tand\nnewlines   ",
    "İstanbul ß ﬁ Ⅰ ½ Ａ",
]


def write(target, data):
    d = CORPUS / target
    d.mkdir(parents=True, exist_ok=True)
    (d / sha1(data).hexdigest()).write_bytes(data)


def office_files(dirs):
    for d in dirs:
        for p in sorted(Path(d).rglob("*")):
            if p.suffix.lower() in (".docx", ".xlsx", ".pptx") and p.stat().st_size < 2_000_000:
                yield p


def main():
    for i, name in enumerate(SEEDS):
        with zipfile.ZipFile(FIXTURES / name) as z:
            infos = z.infolist()
            assert len(infos) < 256, name
            for j, info in enumerate(infos):
                write("zip_part", bytes([i, j]) + z.read(info))
            for info in infos:
                if info.filename.endswith("styles.xml"):
                    NUMFMT.extend(re.findall(r'formatCode="([^"]*)"', z.read(info).decode()))
    for p in sorted(FIXTURES.glob("*.*x")):
        if p.suffix in (".docx", ".xlsx", ".pptx"):
            write("read_any", p.read_bytes())
    for p in sorted((FIXTURES / "xls").glob("*.xls")):
        write("read_any", p.read_bytes())
        write("xls", p.read_bytes())
    for p in office_files(sys.argv[1:]):
        write("read_any", p.read_bytes())
    for h in HTML:
        write("docx_html", h)
    # numfmt input layout (arbitrary's derive): f64 LE, bool byte, i64 LE, then the code as the rest.
    for k, code in enumerate(dict.fromkeys(NUMFMT)):
        v = VALUES[k % len(VALUES)]
        write("numfmt", struct.pack("<d", v) + bytes([k & 1]) + struct.pack("<q", k % 50) + code.encode())
    for t in TEXT:
        write("normalize", t.encode())
    for t in sorted(CORPUS.iterdir()):
        print(f"{t.name}: {len(list(t.iterdir()))} seeds")


if __name__ == "__main__":
    main()
