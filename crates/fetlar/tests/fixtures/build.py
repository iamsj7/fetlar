# /// script
# requires-python = ">=3.12"
# dependencies = ["python-pptx>=1.0.2", "pillow>=10.1", "lxml>=5"]
# ///
"""Build the native Office test set (DOCX, XLSX, PPTX) and its ground truth.

    uv run samples/office/build.py            # write every document + <name>.truth.json
    uv run samples/office/build.py --no-lo    # skip the LibreOffice round-trip variants

DOCX and XLSX packages are written by hand (zipfile + raw OOXML) so every hard feature is
exactly what Word / Excel themselves write: content controls, tracked changes, complex fields,
text boxes with a VML fallback, cached formula values, inline strings, hidden sheets. PPTX goes
through python-pptx and is then patched (hidden slide, shapes out of XML order, RTL).

Each truth value is produced by the same code that writes the XML, so the two cannot drift.
`<name>-lo.<ext>` variants are the same documents re-saved by LibreOffice headless (different
XML, same visible content); they share `<name>.truth.json`. See README.md for the conventions.
"""

from __future__ import annotations

import argparse
import datetime as dt
import io
import json
import random
import shutil
import subprocess
import sys
import tempfile
import zipfile
from dataclasses import dataclass, field
from pathlib import Path
from xml.sax.saxutils import escape, quoteattr

HERE = Path(__file__).resolve().parent
ZIP_DATE = (2026, 1, 1, 0, 0, 0)


# ====================================================================== shared helpers


def write_zip(path: Path, parts: dict[str, bytes | str]) -> None:
    """Deterministic OOXML package ([Content_Types].xml first)."""
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name in sorted(parts, key=lambda n: (n != "[Content_Types].xml", n)):
            data = parts[name]
            if isinstance(data, str):
                data = data.encode("utf-8")
            info = zipfile.ZipInfo(name, ZIP_DATE)
            info.compress_type = zipfile.ZIP_DEFLATED
            z.writestr(info, data)


XML_DECL = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'


def text_png(lines: list[str], width: int = 1400, size: int = 72) -> bytes:
    """A white PNG with large black text (for the OCR-an-embedded-image checks)."""
    from PIL import Image, ImageDraw, ImageFont

    font = None
    for cand in (
        "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ):
        if Path(cand).exists():
            font = ImageFont.truetype(cand, size)
            break
    if font is None:
        font = ImageFont.load_default(size=size)
    pad, gap = 60, int(size * 0.5)
    height = pad * 2 + len(lines) * size + (len(lines) - 1) * gap
    img = Image.new("L", (width, height), 255)
    draw = ImageDraw.Draw(img)
    draw.rectangle([8, 8, width - 9, height - 9], outline=0, width=6)
    y = pad
    for ln in lines:
        w = draw.textlength(ln, font=font)
        draw.text(((width - w) / 2, y), ln, fill=0, font=font)
        y += size + gap
    buf = io.BytesIO()
    img.save(buf, "PNG", optimize=True)
    return buf.getvalue()


@dataclass
class Truth:
    lang: str = "en"
    features: list[str] = field(default_factory=list)
    text: list[str] = field(default_factory=list)
    headings: list[list] = field(default_factory=list)
    tables: list[list[list[str]]] = field(default_factory=list)
    lists: list[str] = field(default_factory=list)
    must_not_contain: list[str] = field(default_factory=list)
    image_text: list[str] = field(default_factory=list)
    notes: list[str] = field(default_factory=list)
    probes: dict[str, list[str]] = field(default_factory=dict)
    absent: dict[str, list[str]] = field(default_factory=dict)
    ambiguous: list[str] = field(default_factory=list)

    def probe(self, feature: str, s: str) -> None:
        self.probes.setdefault(feature, []).append(s)
        if feature not in self.features:
            self.features.append(feature)

    def hidden(self, feature: str, s: str) -> None:
        self.must_not_contain.append(s)
        self.absent.setdefault(feature, []).append(s)
        if feature not in self.features:
            self.features.append(feature)

    def dump(self, path: Path) -> None:
        data = {
            "lang": self.lang,
            "features": self.features,
            "text": "\n".join(self.text),
            "headings": self.headings,
            "tables": self.tables,
            "lists": self.lists,
            "must_not_contain": self.must_not_contain,
            "image_text": "\n".join(self.image_text),
            "notes": "\n".join(self.notes),
            "probes": self.probes,
            "absent": self.absent,
            "ambiguous": self.ambiguous,
        }
        path.write_text(json.dumps(data, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")


# ====================================================================== DOCX

W_NS = (
    'xmlns:wpc="http://schemas.microsoft.com/office/word/2010/wordprocessingCanvas" '
    'xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" '
    'xmlns:o="urn:schemas-microsoft-com:office:office" '
    'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" '
    'xmlns:v="urn:schemas-microsoft-com:vml" '
    'xmlns:wp14="http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing" '
    'xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" '
    'xmlns:w10="urn:schemas-microsoft-com:office:word" '
    'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
    'xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" '
    'xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" '
    'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
    'xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" '
    'mc:Ignorable="w14 wp14"'
)
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
CT_W = "application/vnd.openxmlformats-officedocument.wordprocessingml"
REV = 'w:author="Editor" w:date="2026-01-12T10:00:00Z"'


def t_el(text: str, tag: str = "w:t") -> str:
    return f'<{tag} xml:space="preserve">{escape(text)}</{tag}>'


@dataclass
class Part:
    xml: str
    text: str = ""
    after: list[str] = field(default_factory=list)  # lines emitted after the paragraph (text boxes)


class Docx:
    def __init__(self, truth: Truth, rtl: bool = False):
        self.t = truth
        self.rtl = rtl
        self.body: list[str] = []
        self.rels: list[tuple[str, str, str, bool]] = []  # id, type, target, external
        self.media: dict[str, bytes] = {}
        self.footnotes: list[tuple[int, str]] = []
        self.endnotes: list[tuple[int, str]] = []
        self.comments: list[tuple[int, str]] = []
        self.header_paras: list[str] = []
        self.footer_paras: list[str] = []
        self.header_text: list[str] = []
        self.footer_text: list[str] = []
        self._ids = 100
        self.props = {"title": "", "company": ""}

    def nid(self) -> int:
        self._ids += 1
        return self._ids

    # ------------------------------------------------------------- runs / inline parts
    def rpr(self, b=False, i=False, u=False, vanish=False, rtl=None, font=None, style=None, sz=None) -> str:
        rtl = self.rtl if rtl is None else rtl
        out = ""
        if style:
            out += f'<w:rStyle w:val="{style}"/>'
        if font:
            out += f'<w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/>'
        if b:
            out += "<w:b/><w:bCs/>"
        if i:
            out += "<w:i/><w:iCs/>"
        if u:
            out += '<w:u w:val="single"/>'
        if vanish:
            out += "<w:vanish/>"
        if sz:
            out += f'<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/>'
        if rtl:
            out += '<w:rtl/><w:lang w:bidi="ar-SA"/>'
        return f"<w:rPr>{out}</w:rPr>" if out else ""

    def R(self, text: str, **fmt) -> Part:
        return Part(f"<w:r>{self.rpr(**fmt)}{t_el(text)}</w:r>", text)

    def B(self, text: str) -> Part:
        return self.R(text, b=True)

    def I(self, text: str) -> Part:
        return self.R(text, i=True)

    def Tab(self) -> Part:
        return Part("<w:r><w:tab/></w:r>", " ")

    def Br(self) -> Part:
        return Part("<w:r><w:br/></w:r>", "\n")

    def Hidden(self, text: str) -> Part:
        self.t.hidden("hidden_text", text.strip())
        return Part(f"<w:r>{self.rpr(vanish=True)}{t_el(text)}</w:r>", "")

    def Ins(self, text: str) -> Part:
        self.t.probe("tracked_insert", text.strip())
        return Part(f'<w:ins w:id="{self.nid()}" {REV}><w:r>{self.rpr()}{t_el(text)}</w:r></w:ins>', text)

    def Del(self, text: str) -> Part:
        self.t.hidden("tracked_delete", text.strip())
        return Part(
            f'<w:del w:id="{self.nid()}" {REV}><w:r>{self.rpr()}{t_el(text, "w:delText")}</w:r></w:del>', ""
        )

    def Sym(self, font: str, char: str, uni: str) -> Part:
        return Part(f'<w:r><w:sym w:font="{font}" w:char="{char}"/></w:r>', uni)

    def Link(self, text: str, url: str) -> Part:
        rid = f"rIdLink{len(self.rels)}"
        self.rels.append((rid, "hyperlink", url, True))
        self.t.probe("hyperlink", text)
        return Part(
            f'<w:hyperlink r:id="{rid}" w:history="1"><w:r>{self.rpr(style="Hyperlink")}{t_el(text)}</w:r></w:hyperlink>',
            text,
        )

    def FldSimple(self, instr: str, result: str) -> Part:
        self.t.probe("field_simple", result)
        return Part(f"<w:fldSimple w:instr={quoteattr(instr)}><w:r>{self.rpr()}{t_el(result)}</w:r></w:fldSimple>", result)

    def FldComplex(self, instr: str, result: str, leak: str) -> Part:
        """begin / instrText / separate / result / end -- only the result is visible."""
        self.t.probe("field_complex", result)
        self.t.hidden("field_instruction", leak)
        rp = self.rpr()
        xml = (
            f'<w:r>{rp}<w:fldChar w:fldCharType="begin"/></w:r>'
            f"<w:r>{rp}{t_el(instr, 'w:instrText')}</w:r>"
            f'<w:r>{rp}<w:fldChar w:fldCharType="separate"/></w:r>'
            f"<w:r>{rp}{t_el(result)}</w:r>"
            f'<w:r>{rp}<w:fldChar w:fldCharType="end"/></w:r>'
        )
        return Part(xml, result)

    def Bookmark(self, name: str, text: str) -> Part:
        bid = self.nid()
        return Part(
            f'<w:bookmarkStart w:id="{bid}" w:name="{name}"/><w:r>{self.rpr()}{t_el(text)}</w:r><w:bookmarkEnd w:id="{bid}"/>',
            text,
        )

    def Footnote(self, text: str, endnote: bool = False) -> Part:
        store = self.endnotes if endnote else self.footnotes
        fid = len(store) + 1
        store.append((fid, text))
        self.t.probe("endnote" if endnote else "footnote", text)
        tag, style = ("endnoteReference", "EndnoteReference") if endnote else ("footnoteReference", "FootnoteReference")
        return Part(f'<w:r><w:rPr><w:rStyle w:val="{style}"/></w:rPr><w:{tag} w:id="{fid}"/></w:r>', "")

    def Comment(self, anchor: str, comment: str) -> Part:
        cid = len(self.comments)
        self.comments.append((cid, comment))
        self.t.hidden("comment", comment)
        return Part(
            f'<w:commentRangeStart w:id="{cid}"/><w:r>{self.rpr()}{t_el(anchor)}</w:r><w:commentRangeEnd w:id="{cid}"/>'
            f'<w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:commentReference w:id="{cid}"/></w:r>',
            anchor,
        )

    def InlineSdt(self, text: str, tag: str, kind: str = "text", **kw) -> Part:
        sid = self.nid()
        extra = ""
        if kind == "date":
            extra = (
                f'<w:date w:fullDate="{kw["iso"]}T00:00:00Z"><w:dateFormat w:val="dd/MM/yyyy"/>'
                '<w:lid w:val="en-GB"/><w:storeMappedDataAs w:val="dateTime"/><w:calendar w:val="gregorian"/></w:date>'
            )
        elif kind == "dropdown":
            items = "".join(
                f"<w:listItem w:displayText={quoteattr(d)} w:value={quoteattr(v)}/>" for d, v in kw["items"]
            )
            extra = f"<w:dropDownList>{items}</w:dropDownList>"
        elif kind == "checkbox":
            extra = (
                f'<w14:checkbox><w14:checked w14:val="{1 if kw["checked"] else 0}"/>'
                '<w14:checkedState w14:val="2612" w14:font="MS Gothic"/>'
                '<w14:uncheckedState w14:val="2610" w14:font="MS Gothic"/></w14:checkbox>'
            )
        else:
            extra = "<w:text/>"
        rp = self.rpr(font="MS Gothic") if kind == "checkbox" else self.rpr()
        xml = (
            f'<w:sdt><w:sdtPr><w:alias w:val="{tag}"/><w:tag w:val="{tag}"/><w:id w:val="{sid}"/>{extra}</w:sdtPr>'
            f"<w:sdtContent><w:r>{rp}{t_el(text)}</w:r></w:sdtContent></w:sdt>"
        )
        if kind != "checkbox":
            self.t.probe("sdt_inline", text)
        return Part(xml, text)

    def Image(self, png: bytes, lines: list[str], cx_in: float = 4.0) -> Part:
        n = len(self.media) + 1
        name = f"image{n}.png"
        self.media[name] = png
        rid = f"rIdImg{n}"
        self.rels.append((rid, "image", f"media/{name}", False))
        from PIL import Image as PILImage

        w, h = PILImage.open(io.BytesIO(png)).size
        cx = int(cx_in * 914400)
        cy = int(cx * h / w)
        pid = self.nid()
        self.t.image_text.extend(lines)
        if "image_ocr" not in self.t.features:
            self.t.features.append("image_ocr")
        xml = (
            f'<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/>'
            f'<wp:effectExtent l="0" t="0" r="0" b="0"/><wp:docPr id="{pid}" name="Picture {n}"/>'
            '<wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect="1"/></wp:cNvGraphicFramePr>'
            '<a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic>'
            f'<pic:nvPicPr><pic:cNvPr id="{pid}" name="{name}"/><pic:cNvPicPr/></pic:nvPicPr>'
            f'<pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>'
            f'<pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>'
            '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>'
            "</wp:inline></w:drawing></w:r>"
        )
        return Part(xml, "")

    def TextBox(self, paras: list[str]) -> Part:
        """A floating text box as Word writes it: DrawingML (wps) choice + VML fallback, both
        holding the same w:txbxContent. Visible once; its lines follow the anchor paragraph."""
        inner = "".join(f"<w:p><w:r>{self.rpr()}{t_el(p)}</w:r></w:p>" for p in paras)
        did = self.nid()
        for p in paras:
            self.t.probe("text_box", p)
        cx, cy = 3600000, 720000
        xml = (
            "<w:r><mc:AlternateContent><mc:Choice Requires=\"wps\"><w:drawing>"
            '<wp:anchor distT="45720" distB="45720" distL="114300" distR="114300" simplePos="0" '
            'relativeHeight="251659264" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">'
            '<wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>'
            '<wp:positionV relativeFrom="paragraph"><wp:posOffset>228600</wp:posOffset></wp:positionV>'
            f'<wp:extent cx="{cx}" cy="{cy}"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapTopAndBottom/>'
            f'<wp:docPr id="{did}" name="Text Box {did}"/><wp:cNvGraphicFramePr/>'
            '<a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">'
            '<wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/>'
            f'<a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>'
            '<a:ln w="9525"><a:solidFill><a:srgbClr val="000000"/></a:solidFill></a:ln></wps:spPr>'
            f"<wps:txbx><w:txbxContent>{inner}</w:txbxContent></wps:txbx>"
            '<wps:bodyPr rot="0" vert="horz" wrap="square" lIns="91440" tIns="45720" rIns="91440" bIns="45720" anchor="t">'
            "<a:noAutofit/></wps:bodyPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice>"
            f'<mc:Fallback><w:pict><v:shapetype id="_x0000_t202" coordsize="21600,21600" o:spt="202" path="m,l,21600r21600,l21600,xe"/>'
            f'<v:shape id="TextBox{did}" o:spid="_x0000_s{did}" type="#_x0000_t202" '
            'style="position:absolute;margin-top:18pt;width:283.5pt;height:56.7pt;z-index:251659264">'
            f"<v:textbox><w:txbxContent>{inner}</w:txbxContent></v:textbox></v:shape></w:pict></mc:Fallback>"
            "</mc:AlternateContent></w:r>"
        )
        return Part(xml, "", after=list(paras))

    # ------------------------------------------------------------- blocks
    def ppr(self, style=None, num=None, jc=None, bidi=None, deleted=False, inserted=False) -> str:
        bidi = self.rtl if bidi is None else bidi
        out = ""
        if style:
            out += f'<w:pStyle w:val="{style}"/>'
        if num:
            out += f'<w:numPr><w:ilvl w:val="{num[1]}"/><w:numId w:val="{num[0]}"/></w:numPr>'
        if bidi:
            out += "<w:bidi/>"
        if jc:
            out += f'<w:jc w:val="{jc}"/>'
        if deleted:
            out += f'<w:rPr><w:del w:id="{self.nid()}" {REV}/></w:rPr>'
        if inserted:
            out += f'<w:rPr><w:ins w:id="{self.nid()}" {REV}/></w:rPr>'
        return f"<w:pPr>{out}</w:pPr>" if out else ""

    def para(self, parts: list[Part | str], **ppr) -> Part:
        parts = [self.R(p) if isinstance(p, str) else p for p in parts]
        xml = f"<w:p>{self.ppr(**ppr)}{''.join(p.xml for p in parts)}</w:p>"
        after = [ln for p in parts for ln in p.after]
        return Part(xml, "".join(p.text for p in parts), after)

    def add(self, part: Part) -> None:
        self.body.append(part.xml)
        for ln in part.text.split("\n"):
            if ln.strip():
                self.t.text.append(ln.strip())
        self.t.text.extend(part.after)

    def p(self, *parts, **ppr) -> Part:
        part = self.para(list(parts), **ppr)
        self.add(part)
        return part

    def h(self, level: int, text: str) -> None:
        style = "Title" if level == 0 else f"Heading{level}"
        self.p(text, style=style)
        self.t.headings.append([level, text])
        self.t.probe("headings", text)

    def li(self, num_id: int, level: int, *parts) -> None:
        part = self.p(*parts, style="ListParagraph", num=(num_id, level))
        self.t.lists.append(part.text.strip())
        self.t.probe("nested_list" if level else "list", part.text.strip())

    def block_sdt(self, tag: str, *paras: Part) -> None:
        sid = self.nid()
        inner = "".join(p.xml for p in paras)
        self.body.append(
            f'<w:sdt><w:sdtPr><w:alias w:val="{tag}"/><w:tag w:val="{tag}"/><w:id w:val="{sid}"/></w:sdtPr>'
            f"<w:sdtContent>{inner}</w:sdtContent></w:sdt>"
        )
        for p in paras:
            self.t.text.append(p.text.strip())
            self.t.probe("sdt_block", p.text.strip())

    def table(self, rows: list[list], bidi: bool | None = None, record: bool = True, feature: str | None = None,
              width: int = 9000):
        """rows: list of rows; a row is a list of cells or ("sdt", [cells]) for a row-level content
        control. A cell is a str, or a dict(text|parts, span, vmerge, nested, sdt). Returns
        (xml, grid, lines, nested_tables) and records into the truth when record=True."""
        bidi = self.rtl if bidi is None else bidi
        ncols = max(sum(c.get("span", 1) if isinstance(c, dict) else 1 for c in _cells(r)) for r in rows)
        grid: list[list[str]] = []
        lines: list[str] = []
        nested_tables: list = []
        trs = []
        for row in rows:
            row_sdt = isinstance(row, tuple)
            cells = _cells(row)
            tcs, grow, extra_lines = [], [], []
            for c in cells:
                c = {"text": c} if isinstance(c, str) else dict(c)
                span = c.get("span", 1)
                tcpr = f'<w:tcW w:w="{int(width / ncols * span)}" w:type="dxa"/>'
                if span > 1:
                    tcpr += f'<w:gridSpan w:val="{span}"/>'
                if c.get("vmerge") == "restart":
                    tcpr += '<w:vMerge w:val="restart"/>'
                elif c.get("vmerge") == "continue":
                    tcpr += "<w:vMerge/>"
                cont = c.get("vmerge") == "continue"
                parts = c.get("parts") or [c.get("text", "")]
                if cont:
                    parts = [""]
                ppart = self.para(parts, bidi=bidi)
                body = ppart.xml
                ctext = ppart.text.strip()
                if c.get("nested"):
                    nxml, ngrid, nlines, nn = self.table(c["nested"], bidi=bidi, record=False, width=width // ncols - 300)
                    body = (ppart.xml if ctext else "") + nxml + "<w:p/>"
                    nested_tables += [ngrid] + nn
                    extra_lines += nlines
                    self.t.features.append("nested_table") if "nested_table" not in self.t.features else None
                tc = f"<w:tc><w:tcPr>{tcpr}</w:tcPr>{body}</w:tc>"
                if c.get("sdt"):
                    sid = self.nid()
                    tc = (
                        f'<w:sdt><w:sdtPr><w:tag w:val="{c["sdt"]}"/><w:id w:val="{sid}"/></w:sdtPr>'
                        f"<w:sdtContent>{tc}</w:sdtContent></w:sdt>"
                    )
                    self.t.probe("sdt_cell", ctext)
                tcs.append(tc)
                grow += [ctext] + [""] * (span - 1)
                if span > 1 or c.get("vmerge"):
                    self.t.features.append("merged_cells") if "merged_cells" not in self.t.features else None
            tr = f"<w:tr>{''.join(tcs)}</w:tr>"
            if row_sdt:
                sid = self.nid()
                tr = f'<w:sdt><w:sdtPr><w:tag w:val="row"/><w:id w:val="{sid}"/></w:sdtPr><w:sdtContent>{tr}</w:sdtContent></w:sdt>'
                for v in grow:
                    if v:
                        self.t.probe("sdt_row", v)
            trs.append(tr)
            grid.append(grow)
            lines.append(" | ".join(grow).strip())
            lines += extra_lines
        tblpr = f'<w:tblStyle w:val="TableGrid"/><w:tblW w:w="{width}" w:type="dxa"/>'
        if bidi:
            tblpr += "<w:bidiVisual/>"
            self.t.features.append("rtl_table") if "rtl_table" not in self.t.features else None
        gridcols = "".join(f'<w:gridCol w:w="{int(width / ncols)}"/>' for _ in range(ncols))
        xml = f"<w:tbl><w:tblPr>{tblpr}<w:tblLook w:val=\"04A0\"/></w:tblPr><w:tblGrid>{gridcols}</w:tblGrid>{''.join(trs)}</w:tbl>"
        if record:
            self.body.append(xml)
            self.t.tables.append(grid)
            self.t.tables.extend(nested_tables)
            self.t.text.extend(ln for ln in lines if ln.replace("|", "").strip())
            if feature:
                for row in grid:
                    for v in row:
                        if v:
                            self.t.probe(feature, v)
        return xml, grid, lines, nested_tables

    def header(self, text: str) -> None:
        self.header_paras.append(self.para([text], jc="center").xml)
        self.header_text.append(text)
        self.t.probe("header", text)

    def footer(self, text: str) -> None:
        self.footer_paras.append(self.para([text], jc="center").xml)
        self.footer_text.append(text)
        self.t.probe("footer", text)

    # ------------------------------------------------------------- package
    def save(self, path: Path) -> None:
        # Final truth order: header, body, footnotes, endnotes, footer.
        t = self.t
        t.text = self.header_text + t.text + [x for _, x in self.footnotes] + [x for _, x in self.endnotes] + self.footer_text

        sect = (
            '<w:sectPr><w:headerReference w:type="default" r:id="rIdHdr1"/>'
            '<w:footerReference w:type="default" r:id="rIdFtr1"/>'
            '<w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" '
            'w:header="708" w:footer="708" w:gutter="0"/>' + ("<w:bidi/>" if self.rtl else "") + "</w:sectPr>"
        )
        doc = f"{XML_DECL}<w:document {W_NS}><w:body>{''.join(self.body)}{sect}</w:body></w:document>"

        def notes_xml(kind: str, items) -> str:
            tag, ref, style = (
                ("w:footnote", "w:footnoteRef", "FootnoteText") if kind == "foot" else ("w:endnote", "w:endnoteRef", "EndnoteText")
            )
            refstyle = "FootnoteReference" if kind == "foot" else "EndnoteReference"
            seps = (
                f'<{tag} w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></{tag}>'
                f'<{tag} w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></{tag}>'
            )
            body = "".join(
                f'<{tag} w:id="{i}"><w:p><w:pPr><w:pStyle w:val="{style}"/>{"<w:bidi/>" if self.rtl else ""}</w:pPr>'
                f'<w:r><w:rPr><w:rStyle w:val="{refstyle}"/></w:rPr><{ref}/></w:r>'
                f"<w:r>{self.rpr()}{t_el(' ' + x)}</w:r></w:p></{tag}>"
                for i, x in items
            )
            root = "w:footnotes" if kind == "foot" else "w:endnotes"
            return f"{XML_DECL}<{root} {W_NS}>{seps}{body}</{root}>"

        comments = (
            f"{XML_DECL}<w:comments {W_NS}>"
            + "".join(
                f'<w:comment w:id="{i}" w:author="Reviewer" w:date="2026-01-12T09:00:00Z" w:initials="RV">'
                f'<w:p><w:pPr><w:pStyle w:val="CommentText"/></w:pPr><w:r><w:rPr><w:rStyle w:val="CommentReference"/></w:rPr><w:annotationRef/></w:r>'
                f"<w:r>{t_el(x)}</w:r></w:p></w:comment>"
                for i, x in self.comments
            )
            + "</w:comments>"
        )
        hdr = f"{XML_DECL}<w:hdr {W_NS}>{''.join(self.header_paras) or '<w:p/>'}</w:hdr>"
        ftr = f"{XML_DECL}<w:ftr {W_NS}>{''.join(self.footer_paras) or '<w:p/>'}</w:ftr>"
        settings = (
            f"{XML_DECL}<w:settings {W_NS}><w:zoom w:percent=\"100\"/><w:defaultTabStop w:val=\"720\"/>"
            '<w:characterSpacingControl w:val="doNotCompress"/>'
            '<w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr>'
            '<w:endnotePr><w:endnote w:id="-1"/><w:endnote w:id="0"/></w:endnotePr>'
            '<w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat>'
            "</w:settings>"
        )
        rels = [
            ("rIdStyles", "styles", "styles.xml", False),
            ("rIdNum", "numbering", "numbering.xml", False),
            ("rIdSettings", "settings", "settings.xml", False),
            ("rIdFoot", "footnotes", "footnotes.xml", False),
            ("rIdEnd", "endnotes", "endnotes.xml", False),
            ("rIdComments", "comments", "comments.xml", False),
            ("rIdHdr1", "header", "header1.xml", False),
            ("rIdFtr1", "footer", "footer1.xml", False),
        ] + self.rels
        rels_xml = (
            f'{XML_DECL}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            + "".join(
                f'<Relationship Id="{i}" Type="{REL}/{ty}" Target={quoteattr(tg)}{" TargetMode=\"External\"" if ext else ""}/>'
                for i, ty, tg, ext in rels
            )
            + "</Relationships>"
        )
        ct = (
            f'{XML_DECL}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            '<Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/>'
            f'<Override PartName="/word/document.xml" ContentType="{CT_W}.document.main+xml"/>'
            f'<Override PartName="/word/styles.xml" ContentType="{CT_W}.styles+xml"/>'
            f'<Override PartName="/word/numbering.xml" ContentType="{CT_W}.numbering+xml"/>'
            f'<Override PartName="/word/settings.xml" ContentType="{CT_W}.settings+xml"/>'
            f'<Override PartName="/word/footnotes.xml" ContentType="{CT_W}.footnotes+xml"/>'
            f'<Override PartName="/word/endnotes.xml" ContentType="{CT_W}.endnotes+xml"/>'
            f'<Override PartName="/word/comments.xml" ContentType="{CT_W}.comments+xml"/>'
            f'<Override PartName="/word/header1.xml" ContentType="{CT_W}.header+xml"/>'
            f'<Override PartName="/word/footer1.xml" ContentType="{CT_W}.footer+xml"/>'
            '<Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>'
            '<Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>'
            "</Types>"
        )
        parts = {
            "[Content_Types].xml": ct,
            "_rels/.rels": ROOT_RELS,
            "docProps/core.xml": core_xml(self.props["title"]),
            "docProps/app.xml": app_xml("Microsoft Office Word", self.props["company"]),
            "word/document.xml": doc,
            "word/_rels/document.xml.rels": rels_xml,
            "word/styles.xml": docx_styles(self.rtl),
            "word/numbering.xml": DOCX_NUMBERING,
            "word/settings.xml": settings,
            "word/footnotes.xml": notes_xml("foot", self.footnotes),
            "word/endnotes.xml": notes_xml("end", self.endnotes),
            "word/comments.xml": comments,
            "word/header1.xml": hdr,
            "word/footer1.xml": ftr,
        }
        for name, data in self.media.items():
            parts[f"word/media/{name}"] = data
        write_zip(path, parts)


def _cells(row):
    return row[1] if isinstance(row, tuple) else row


ROOT_RELS = (
    f'{XML_DECL}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
    f'<Relationship Id="rId1" Type="{REL}/officeDocument" Target="word/document.xml"/>'
    '<Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/>'
    f'<Relationship Id="rId3" Type="{REL}/extended-properties" Target="docProps/app.xml"/>'
    "</Relationships>"
)


def core_xml(title: str) -> str:
    return (
        f"{XML_DECL}<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" "
        'xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" '
        'xmlns:dcmitype="http://purl.org/dc/dcmitype/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance">'
        f"<dc:title>{escape(title)}</dc:title><dc:creator>Example Author</dc:creator>"
        '<dcterms:created xsi:type="dcterms:W3CDTF">2026-01-10T08:00:00Z</dcterms:created>'
        '<dcterms:modified xsi:type="dcterms:W3CDTF">2026-01-12T10:00:00Z</dcterms:modified>'
        "</cp:coreProperties>"
    )


def app_xml(app: str, company: str) -> str:
    return (
        f'{XML_DECL}<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties" '
        'xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">'
        f"<Application>{escape(app)}</Application><Company>{escape(company)}</Company></Properties>"
    )


def docx_styles(rtl: bool) -> str:
    def pstyle(sid, name, extra_ppr="", extra_rpr="", based="Normal", outline=None):
        ol = f'<w:outlineLvl w:val="{outline}"/>' if outline is not None else ""
        return (
            f'<w:style w:type="paragraph" w:styleId="{sid}"><w:name w:val="{name}"/><w:basedOn w:val="{based}"/>'
            f'<w:next w:val="Normal"/><w:uiPriority w:val="9"/><w:qFormat/><w:pPr><w:keepNext/>{extra_ppr}{ol}</w:pPr>'
            f"<w:rPr>{extra_rpr}</w:rPr></w:style>"
        )

    font = "Arial"
    return (
        f"{XML_DECL}<w:styles {W_NS}>"
        f'<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:eastAsia="{font}" w:cs="{font}"/>'
        '<w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US" w:eastAsia="en-US" w:bidi="ar-SA"/></w:rPr></w:rPrDefault>'
        '<w:pPrDefault><w:pPr><w:spacing w:after="160" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults>'
        '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/>'
        + ("<w:pPr><w:bidi/></w:pPr>" if rtl else "")
        + "</w:style>"
        + '<w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/></w:style>'
        + pstyle("Title", "Title", '<w:spacing w:after="80"/>', '<w:sz w:val="56"/><w:szCs w:val="56"/>')
        + pstyle("Heading1", "heading 1", '<w:spacing w:before="360" w:after="80"/>', '<w:b/><w:sz w:val="36"/><w:szCs w:val="36"/>', outline=0)
        + pstyle("Heading2", "heading 2", '<w:spacing w:before="160" w:after="80"/>', '<w:b/><w:sz w:val="30"/><w:szCs w:val="30"/>', outline=1)
        + pstyle("Heading3", "heading 3", '<w:spacing w:before="160" w:after="80"/>', '<w:b/><w:sz w:val="26"/><w:szCs w:val="26"/>', outline=2)
        + '<w:style w:type="paragraph" w:styleId="ListParagraph"><w:name w:val="List Paragraph"/><w:basedOn w:val="Normal"/>'
        '<w:uiPriority w:val="34"/><w:qFormat/><w:pPr><w:ind w:left="720"/><w:contextualSpacing/></w:pPr></w:style>'
        '<w:style w:type="paragraph" w:styleId="FootnoteText"><w:name w:val="footnote text"/><w:basedOn w:val="Normal"/>'
        '<w:pPr><w:spacing w:after="0"/></w:pPr><w:rPr><w:sz w:val="20"/></w:rPr></w:style>'
        '<w:style w:type="paragraph" w:styleId="EndnoteText"><w:name w:val="endnote text"/><w:basedOn w:val="Normal"/>'
        '<w:pPr><w:spacing w:after="0"/></w:pPr><w:rPr><w:sz w:val="20"/></w:rPr></w:style>'
        '<w:style w:type="paragraph" w:styleId="CommentText"><w:name w:val="annotation text"/><w:basedOn w:val="Normal"/></w:style>'
        '<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>'
        '<w:style w:type="character" w:styleId="EndnoteReference"><w:name w:val="endnote reference"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style>'
        '<w:style w:type="character" w:styleId="CommentReference"><w:name w:val="annotation reference"/><w:rPr><w:sz w:val="16"/></w:rPr></w:style>'
        '<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style>'
        '<w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/>'
        '<w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr></w:style>'
        '<w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/><w:pPr><w:spacing w:after="0"/></w:pPr>'
        '<w:tblPr><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:left w:val="single" w:sz="4" w:space="0" w:color="auto"/>'
        '<w:bottom w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:right w:val="single" w:sz="4" w:space="0" w:color="auto"/>'
        '<w:insideH w:val="single" w:sz="4" w:space="0" w:color="auto"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="auto"/></w:tblBorders></w:tblPr></w:style>'
        "</w:styles>"
    )


def _lvl(i: int, fmt: str, text: str, font: str | None = None) -> str:
    rpr = f'<w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}" w:hint="default"/></w:rPr>' if font else ""
    return (
        f'<w:lvl w:ilvl="{i}"><w:start w:val="1"/><w:numFmt w:val="{fmt}"/><w:lvlText w:val="{text}"/>'
        f'<w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{720 * (i + 1)}" w:hanging="360"/></w:pPr>{rpr}</w:lvl>'
    )


DOCX_NUMBERING = (
    f"{XML_DECL}<w:numbering {W_NS}>"
    '<w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="hybridMultilevel"/>'
    + _lvl(0, "bullet", "", "Symbol")
    + _lvl(1, "bullet", "o", "Courier New")
    + _lvl(2, "bullet", "", "Wingdings")
    + "</w:abstractNum>"
    '<w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="hybridMultilevel"/>'
    + _lvl(0, "decimal", "%1.")
    + _lvl(1, "lowerLetter", "%2.")
    + _lvl(2, "lowerRoman", "%3.")
    + "</w:abstractNum>"
    '<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>'
    '<w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num>'
    '<w:num w:numId="3"><w:abstractNumId w:val="1"/></w:num>'
    "</w:numbering>"
)


def build_docx_features(out: Path) -> Truth:
    t = Truth(lang="en")
    d = Docx(t)
    d.props = {"title": "Operations Review Q3 2026", "company": "Example Trading LLC"}
    d.header("Example Trading LLC - Quarterly Operations Report")
    d.footer("Example Trading LLC - Internal use")

    d.h(0, "Quarterly Operations Report")
    d.p("Document title: ", d.FldSimple(" TITLE \\* MERGEFORMAT ", "Operations Review Q3 2026"))
    t.hidden("field_instruction", "MERGEFORMAT")
    d.p("Prepared by ", d.FldComplex(" DOCPROPERTY Company \\* MERGEFORMAT ", "Example Trading LLC", "DOCPROPERTY"),
        " for the board, contract ", d.Bookmark("ContractNo", "EX-2026-0042"), ".")

    d.h(1, "Summary")
    # Runs split mid-word with different formatting must join without spaces.
    d.p("Revenue grew ", d.B("signi"), d.I("fi"), "cantly in the ", d.B("third"), " quarter",
        d.Footnote("Figures are unaudited and rounded to the nearest thousand."),
        ", driven by ", d.I("re"), d.B("export"), "ing to new markets and ", d.R("Un", u=True), d.B("break"), "able",
        " delivery commitments.")
    for w in ("significantly", "reexporting", "Unbreakable"):
        t.probe("split_runs", w)
    d.p("Item code:", d.Tab(), "EX-100", d.Tab(), "Qty:", d.Tab(), "25")
    t.probe("tabs", "Item code: EX-100 Qty: 25")
    d.p("Example Trading LLC", d.Br(), "Building 12, Example Street", d.Br(), "Example City 10001")
    t.probe("line_breaks", "Building 12, Example Street")
    d.p("Operating temperature: 25", d.Sym("Symbol", "F0B0", "°"), "C. Copyright © 2026. Flow: intake → review → approval.")
    t.probe("symbols", "25°C")
    t.ambiguous.append("w:sym Symbol F0B0 is recorded as U+00B0 DEGREE SIGN; a tool may emit the private-use U+F0B0 instead.")
    d.p("See ", d.Link("the operations portal", "https://portal.example.com/ops"), " for live dashboards.")
    d.p("Contract reference: ", d.FldComplex(" REF ContractNo \\h ", "EX-2026-0042", "ContractNo"),
        d.Footnote("Contract numbers follow the EX-year-sequence scheme.", endnote=True))

    d.h(2, "Regional performance")
    d.table(
        [
            [{"text": "Region", "vmerge": "restart"}, {"text": "Units sold", "span": 3}],
            [{"text": "", "vmerge": "continue"}, "Q1", "Q2", "Q3"],
            ["North", "1,200", "1,350", "1,500"],
            ["South", "980", "1,010", "1,120"],
            [{"text": "Total"}, "2,180", "2,360", "2,620"],
        ],
        feature="table_merged",
    )
    d.p("Unit counts exclude returns.")

    d.h(2, "Contacts")
    d.table(
        [
            ["Office", "Details"],
            ["Head office", {"text": "", "nested": [["Phone", "+1 555 0100"], ["Email", "ops@example.com"]]}],
            ["Branch", "Example City branch, Building 7"],
        ]
    )
    t.probe("nested_table", "ops@example.com")

    d.h(2, "Action items")
    d.li(1, 0, "Expand the warehouse in Example City")
    d.li(1, 1, "Phase 1: install new racking")
    d.li(1, 1, "Phase 2: add cold storage")
    d.li(1, 2, "Target temperature 2 to 8 degrees")
    d.li(1, 0, "Hire two logistics coordinators")

    d.h(3, "Timeline")
    d.li(2, 0, "Approve the budget")
    d.li(2, 0, "Sign the contracts")
    d.li(2, 1, "Main contractor")
    d.li(2, 1, "Electrical subcontractor")
    d.li(2, 0, "Start the works")

    d.h(2, "Warehouse plan")
    d.p("The warehouse plan is summarised in the box below.",
        d.TextBox(["Key figure: 3 new loading bays", "Completion target: June 2026"]))
    d.p("Gate clearance record:")
    img_lines = ["SHIPMENT 7781 CLEARED", "PORT OF EXAMPLE GATE 4"]
    d.p(d.Image(text_png(img_lines), img_lines))

    d.h(2, "ملخص باللغة العربية")
    d.p(d.R("ارتفعت الإيرادات بنسبة ١٢٪ في الربع الثالث، وبلغ عدد الشحنات ٣٬٤٥٠ شحنة.", rtl=True), bidi=True, jc="right")
    t.probe("arabic", "ارتفعت الإيرادات بنسبة ١٢٪ في الربع الثالث")
    d.p("Prepared for internal planning; figures in USD.")
    d.save(out)
    t.features = sorted(set(t.features))
    return t


def build_docx_form(out: Path) -> Truth:
    t = Truth(lang="en")
    d = Docx(t)
    d.props = {"title": "Application for Trade License Renewal", "company": "Ministry of Example"}
    d.header("Ministry of Example - Licensing Department")
    d.footer("Form ML-12 (rev. 2026)")

    d.h(0, "Ministry of Example")
    d.h(1, "Application for Trade License Renewal")
    d.p(d.R("طلب تجديد رخصة تجارية", rtl=True), bidi=True)
    t.probe("arabic", "طلب تجديد رخصة تجارية")

    d.h(2, "Section A - Applicant")
    d.block_sdt("applicant", d.para(["Applicant: Example Trading LLC"]), d.para(["Trade name: Example Trading"]))
    d.p("License number: ", d.InlineSdt("TL-55210", "license"), d.Tab(), "Issue date: ",
        d.InlineSdt("15/01/2026", "issue_date", "date", iso="2026-01-15"))
    d.p("Activity type: ", d.InlineSdt("General Trading", "activity", "dropdown",
                                       items=[("General Trading", "GT"), ("Logistics Services", "LS"), ("Consulting", "CO")]))
    t.hidden("sdt_unselected_option", "Logistics Services")
    d.p(d.InlineSdt("☒", "renewal", "checkbox", checked=True), " Renewal ",
        d.InlineSdt("☐", "new", "checkbox", checked=False), " New application")
    t.probe("sdt_checkbox", "☒ Renewal")
    t.ambiguous.append("Checkbox content controls are recorded with their displayed glyphs ☒/☐ (U+2612, U+2610).")

    d.h(2, "Section B - Details")
    d.table(
        [
            ["Field", "الحقل", "Value"],
            ["Company name", "اسم الشركة", {"text": "Example Trading LLC", "sdt": "company"}],
            ("sdt", ["Commercial register", "السجل التجاري", "CR-778812"]),
            ["Contact email", "البريد الإلكتروني", {"text": "licensing@example.com", "sdt": "email"}],
            ["Employees", "عدد الموظفين", "48"],
        ],
        feature="form_table",
    )
    d.p("Office use only: ", d.Hidden("HIDDEN-CODE-5521 internal routing"), "see the stamp below.")

    d.h(2, "Section C - Declaration")
    d.p("The applicant shall submit ", d.Del("notarised triplicate"), d.Ins("two"), " ",
        d.Comment("certified copies", "Reviewer: confirm the copy count with legal"),
        " within ", d.Del("ninety"), d.Ins("fourteen"), " days of approval.")
    t.probe("tracked_changes", "The applicant shall submit two certified copies within fourteen days of approval.")
    # A whole deleted paragraph and a whole inserted paragraph.
    d.body.append(d.para([d.Del("This clause about legacy permits is withdrawn.")], deleted=True).xml)
    d.p(d.Ins("Electronic submissions are accepted through the licensing portal."), inserted=True)
    d.p("I declare that the information provided is complete and correct.")
    d.p("Signature:", d.Tab(), d.Tab(), "Date:", d.Tab(), d.InlineSdt("20/01/2026", "sign_date", "date", iso="2026-01-20"))
    d.save(out)
    t.features = sorted(set(t.features))
    return t


def build_docx_letter_ar(out: Path) -> Truth:
    t = Truth(lang="ar")
    d = Docx(t, rtl=True)
    d.props = {"title": "خطاب تجديد الترخيص", "company": "وزارة المثال"}
    d.header("وزارة المثال - إدارة التراخيص")
    d.footer("هاتف: ٨٠٠١٢٣٤ - البريد: info@example.gov")
    t.features += ["rtl", "arabic_digits"]

    d.h(0, "وزارة المثال")
    d.h(1, "خطاب بشأن تجديد الترخيص التجاري")
    d.p("التاريخ: ١٥ يناير ٢٠٢٦", jc="left")
    d.p("الرقم المرجعي: ", d.R("EX-2026-0042", rtl=False))
    t.probe("mixed_bidi", "EX-2026-0042")
    d.p("السادة / شركة المثال للتجارة (", d.R("Example Trading LLC", rtl=False), ") المحترمين،")
    t.probe("mixed_bidi", "Example Trading LLC")
    d.p("تحية طيبة وبعد،")
    d.p("نود إفادتكم بأنه تمت مراجعة طلب تجديد الترخيص التجاري رقم ٤٥٦٧٨ المقدم بتاريخ ٢ ديسمبر ٢٠٢٥، "
        "وقد تقررت الموافقة عليه وفق الشروط التالية:")
    t.probe("arabic_digits", "٤٥٦٧٨")
    d.li(3, 0, "سداد الرسوم المستحقة خلال ٣٠ يوماً.")
    d.li(3, 0, "تقديم شهادة تأمين سارية المفعول.")
    d.li(3, 1, "تشمل التأمين ضد الحريق والسرقة.")
    d.li(3, 0, "الالتزام بمعايير السلامة المعتمدة.")

    d.h(2, "تفاصيل الرسوم")
    d.table(
        [
            ["البند", "المبلغ (ريال)", "ملاحظات"],
            ["رسوم التجديد", "٢٬٥٠٠", "تدفع مرة واحدة"],
            ["رسوم الفحص", "750", "تشمل زيارة ميدانية"],
            ["الإجمالي", {"text": "٣٬٢٥٠ ريال", "span": 2}],
        ],
        feature="rtl_table",
    )
    d.p("ملاحظة: ", d.Hidden("ملاحظة داخلية لا تظهر للمراجع "), "تدفع الرسوم إلكترونياً.")
    d.p("وتفضلوا بقبول فائق الاحترام والتقدير،")
    d.p(d.B("مدير إدارة التراخيص"))
    d.save(out)
    t.features = sorted(set(t.features))
    return t


# ====================================================================== XLSX

X_NS = 'xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"'
EPOCH = dt.date(1899, 12, 30)

# style index -> (numFmtId, bold)
NUMFMTS = {
    164: '"$"#,##0.00',
    165: "yyyy-mm-dd",
    166: "0.0%",
    167: '"AED "#,##0.00',
    168: "d mmm yyyy",
    169: "#,##0.00;(#,##0.00)",
}
XF = [  # (numFmtId, fontId)
    (0, 0),  # 0 general
    (0, 1),  # 1 bold
    (3, 0),  # 2 #,##0
    (164, 0),  # 3 $
    (165, 0),  # 4 date iso
    (166, 0),  # 5 0.0%
    (167, 0),  # 6 AED
    (10, 0),  # 7 0.00%
    (168, 0),  # 8 d mmm yyyy
    (169, 0),  # 9 accounting negative
    (9, 0),  # 10 0%
    (4, 0),  # 11 #,##0.00
]
STYLE = {"general": 0, "bold": 1, "int": 2, "usd": 3, "date": 4, "pct1": 5, "aed": 6, "pct2": 7, "date_long": 8, "neg": 9, "pct0": 10, "dec2": 11}


def fmt_display(v, style: str) -> str:
    """What Excel shows for value v in the given style (only the formats used here)."""
    if isinstance(v, bool):
        return "TRUE" if v else "FALSE"
    if isinstance(v, str):
        return v
    if style == "int":
        return f"{v:,.0f}"
    if style == "usd":
        return f"${v:,.2f}"
    if style == "aed":
        return f"AED {v:,.2f}"
    if style == "dec2":
        return f"{v:,.2f}"
    if style == "neg":
        return f"({abs(v):,.2f})" if v < 0 else f"{v:,.2f}"
    if style == "pct0":
        return f"{v * 100:.0f}%"
    if style == "pct1":
        return f"{v * 100:.1f}%"
    if style == "pct2":
        return f"{v * 100:.2f}%"
    if style == "date":
        return v.isoformat()
    if style == "date_long":
        return f"{v.day} {v.strftime('%b')} {v.year}"
    if isinstance(v, float) and v.is_integer():
        return str(int(v))
    return str(v)


def col_letter(c: int) -> str:
    s = ""
    while c:
        c, r = divmod(c - 1, 26)
        s = chr(65 + r) + s
    return s


@dataclass
class XCell:
    value: object
    style: str = "general"
    formula: str | None = None
    inline: bool = False


class Sheet:
    def __init__(self, name: str, state: str = "visible", rtl: bool = False):
        self.name, self.state, self.rtl = name, state, rtl
        self.cells: dict[tuple[int, int], XCell] = {}
        self.merges: list[tuple[int, int, int, int]] = []
        self.widths: dict[int, float] = {}

    def set(self, r: int, c: int, value, style="general", formula=None, inline=False):
        self.cells[(r, c)] = XCell(value, style, formula, inline)

    def row(self, r: int, c0: int, values, styles=None, inline=False):
        for i, v in enumerate(values):
            if v is None:
                continue
            st = styles[i] if styles else "general"
            self.set(r, c0 + i, v, st, inline=inline)

    def bounds(self):
        rs = [r for r, _ in self.cells]
        cs = [c for _, c in self.cells]
        return min(rs), min(cs), max(rs), max(cs)

    def grid(self) -> list[list[str]]:
        r0, c0, r1, c1 = self.bounds()
        g = [["" for _ in range(c1 - c0 + 1)] for _ in range(r1 - r0 + 1)]
        for (r, c), cell in self.cells.items():
            g[r - r0][c - c0] = fmt_display(cell.value, cell.style)
        return g


class Xlsx:
    def __init__(self):
        self.sheets: list[Sheet] = []
        self.sst: list[str] = []
        self.sst_idx: dict[str, int] = {}

    def sheet(self, *a, **kw) -> Sheet:
        s = Sheet(*a, **kw)
        self.sheets.append(s)
        return s

    def _si(self, s: str) -> int:
        if s not in self.sst_idx:
            self.sst_idx[s] = len(self.sst)
            self.sst.append(s)
        return self.sst_idx[s]

    def _cell_xml(self, ref: str, cell: XCell) -> str:
        s = STYLE[cell.style]
        sattr = f' s="{s}"' if s else ""
        v = cell.value
        f = f"<f>{escape(cell.formula)}</f>" if cell.formula else ""
        if isinstance(v, bool):
            return f'<c r="{ref}"{sattr} t="b">{f}<v>{int(v)}</v></c>'
        if isinstance(v, str):
            if cell.formula:
                return f'<c r="{ref}"{sattr} t="str">{f}<v>{escape(v)}</v></c>'
            if cell.inline:
                return f'<c r="{ref}"{sattr} t="inlineStr"><is><t xml:space="preserve">{escape(v)}</t></is></c>'
            return f'<c r="{ref}"{sattr} t="s"><v>{self._si(v)}</v></c>'
        if isinstance(v, dt.date):
            v = (v - EPOCH).days
        return f'<c r="{ref}"{sattr}>{f}<v>{v!r}</v></c>' if isinstance(v, float) else f'<c r="{ref}"{sattr}>{f}<v>{v}</v></c>'

    def _sheet_xml(self, sh: Sheet, active: bool) -> str:
        r0, c0, r1, c1 = sh.bounds()
        rows: dict[int, list] = {}
        for (r, c), cell in sh.cells.items():
            rows.setdefault(r, []).append((c, cell))
        data = "".join(
            f'<row r="{r}">' + "".join(self._cell_xml(f"{col_letter(c)}{r}", cell) for c, cell in sorted(cs)) + "</row>"
            for r, cs in sorted(rows.items())
        )
        view = f'<sheetView workbookViewId="0"{" rightToLeft=\"1\"" if sh.rtl else ""}{" tabSelected=\"1\"" if active else ""}/>'
        cols = ""
        if sh.widths:
            cols = "<cols>" + "".join(f'<col min="{c}" max="{c}" width="{w}" customWidth="1"/>' for c, w in sorted(sh.widths.items())) + "</cols>"
        merges = ""
        if sh.merges:
            merges = f'<mergeCells count="{len(sh.merges)}">' + "".join(
                f'<mergeCell ref="{col_letter(a)}{b}:{col_letter(c)}{d}"/>' for b, a, d, c in sh.merges
            ) + "</mergeCells>"
        return (
            f"{XML_DECL}<worksheet {X_NS}><dimension ref=\"{col_letter(c0)}{r0}:{col_letter(c1)}{r1}\"/>"
            f"<sheetViews>{view}</sheetViews><sheetFormatPr defaultRowHeight=\"15\"/>{cols}"
            f"<sheetData>{data}</sheetData>{merges}"
            '<pageMargins left="0.7" right="0.7" top="0.75" bottom="0.75" header="0.3" footer="0.3"/></worksheet>'
        )

    def save(self, path: Path) -> None:
        sheets_xml = [self._sheet_xml(s, i == 0) for i, s in enumerate(self.sheets)]
        sst = (
            f'{XML_DECL}<sst {X_NS.split(" xmlns:r")[0]} count="{len(self.sst)}" uniqueCount="{len(self.sst)}">'
            + "".join(f'<si><t xml:space="preserve">{escape(s)}</t></si>' for s in self.sst)
            + "</sst>"
        )
        wb = (
            f"{XML_DECL}<workbook {X_NS}><bookViews><workbookView activeTab=\"0\"/></bookViews><sheets>"
            + "".join(
                f'<sheet name={quoteattr(s.name)} sheetId="{i + 1}"{"" if s.state == "visible" else f" state=\"{s.state}\""} r:id="rId{i + 1}"/>'
                for i, s in enumerate(self.sheets)
            )
            + '</sheets><calcPr calcId="191029"/></workbook>'
        )
        n = len(self.sheets)
        wb_rels = (
            f'{XML_DECL}<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">'
            + "".join(f'<Relationship Id="rId{i + 1}" Type="{REL}/worksheet" Target="worksheets/sheet{i + 1}.xml"/>' for i in range(n))
            + f'<Relationship Id="rId{n + 1}" Type="{REL}/styles" Target="styles.xml"/>'
            + f'<Relationship Id="rId{n + 2}" Type="{REL}/sharedStrings" Target="sharedStrings.xml"/>'
            + "</Relationships>"
        )
        styles = (
            f"{XML_DECL}<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">"
            f'<numFmts count="{len(NUMFMTS)}">'
            + "".join(f"<numFmt numFmtId=\"{k}\" formatCode={quoteattr(v)}/>" for k, v in NUMFMTS.items())
            + "</numFmts>"
            '<fonts count="2"><font><sz val="11"/><name val="Calibri"/><family val="2"/></font>'
            '<font><b/><sz val="11"/><name val="Calibri"/><family val="2"/></font></fonts>'
            '<fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>'
            '<borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>'
            '<cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>'
            f'<cellXfs count="{len(XF)}">'
            + "".join(
                f'<xf numFmtId="{nf}" fontId="{fo}" fillId="0" borderId="0" xfId="0"'
                + (' applyNumberFormat="1"' if nf else "")
                + (' applyFont="1"' if fo else "")
                + "/>"
                for nf, fo in XF
            )
            + '</cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>'
        )
        ct = (
            f'{XML_DECL}<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">'
            '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            '<Default Extension="xml" ContentType="application/xml"/>'
            '<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>'
            + "".join(
                f'<Override PartName="/xl/worksheets/sheet{i + 1}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>'
                for i in range(n)
            )
            + '<Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>'
            '<Override PartName="/xl/sharedStrings.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml"/>'
            '<Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>'
            '<Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/>'
            "</Types>"
        )
        parts = {
            "[Content_Types].xml": ct,
            "_rels/.rels": ROOT_RELS.replace("word/document.xml", "xl/workbook.xml"),
            "docProps/core.xml": core_xml(""),
            "docProps/app.xml": app_xml("Microsoft Excel", "Example Trading LLC"),
            "xl/workbook.xml": wb,
            "xl/_rels/workbook.xml.rels": wb_rels,
            "xl/styles.xml": styles,
        }
        for i, sx in enumerate(sheets_xml):
            parts[f"xl/worksheets/sheet{i + 1}.xml"] = sx
        parts["xl/sharedStrings.xml"] = sst  # after the sheets: filled while they are serialised
        write_zip(path, parts)


def record_sheets(t: Truth, wb: Xlsx) -> None:
    for sh in wb.sheets:
        g = sh.grid()
        if sh.state != "visible":
            t.hidden("hidden_sheet", sh.name)
            for row in g:
                for v in row:
                    if v and not v.replace(".", "").isdigit():
                        t.hidden("hidden_sheet", v)
            continue
        t.headings.append([1, sh.name])
        t.text.append(sh.name)
        t.tables.append(g)
        for row in g:
            line = " | ".join(row).strip()
            if line.replace("|", "").strip():
                t.text.append(line)


def build_xlsx_features(out: Path) -> Truth:
    t = Truth(lang="en")
    wb = Xlsx()
    s = wb.sheet("Summary")
    # Empty rows 1-2 and column A; a merged title over B3:G3.
    s.set(3, 2, "Quarterly Sales Summary", "bold")
    s.merges.append((3, 2, 3, 7))
    s.row(5, 2, ["Region", "Units", "Unit Price", "Revenue", "Share", "Last Order"], ["bold"] * 6)
    data = [("North", 1200, 12.5, dt.date(2026, 1, 15)), ("South", 980, 14.25, dt.date(2026, 2, 3)), ("West", 640, 9.75, dt.date(2026, 3, 27))]
    total = sum(u * p for _, u, p, _ in data)
    for i, (reg, units, price, day) in enumerate(data):
        r = 6 + i
        s.set(r, 2, reg)
        s.set(r, 3, units, "int")
        s.set(r, 4, price, "usd")
        s.set(r, 5, units * price, "usd", formula=f"C{r}*D{r}")
        s.set(r, 6, units * price / total, "pct1", formula=f"E{r}/E$9")
        s.set(r, 7, day, "date")
    s.set(9, 2, "Total", "bold")
    s.set(9, 3, sum(u for _, u, _, _ in data), "int", formula="SUM(C6:C8)")
    s.set(9, 5, total, "usd", formula="SUM(E6:E8)")
    s.set(9, 6, 1.0, "pct1", formula="SUM(F6:F8)")
    s.set(11, 2, "Exchange rate")
    s.set(11, 3, 3.6725)
    s.set(12, 2, "Fee (AED)")
    s.set(12, 3, 1234.5, "aed")
    s.set(13, 2, "Growth")
    s.set(13, 3, 0.125, "pct2")
    s.set(14, 2, "Report date")
    s.set(14, 3, dt.date(2026, 3, 31), "date_long")
    s.set(15, 2, "Adjustment")
    s.set(15, 3, -250.0, "neg")
    s.set(16, 2, "Status")
    s.set(16, 3, "Balanced", formula='IF(F9=1,"Balanced","Check")')
    for v in ("$15,000.00", "42.6%", "2026-01-15", "AED 1,234.50", "12.50%", "31 Mar 2026", "(250.00)", "$35,205.00", "1,200"):
        t.probe("number_format", v)
    for v in ("$35,205.00", "Balanced", "100.0%"):
        t.probe("formula_cached", v)
    t.probe("merged_cells", "Quarterly Sales Summary")
    t.features += ["empty_leading_rows_cols"]

    o = wb.sheet("Orders")
    o.row(1, 1, ["Order ID", "Customer", "Product", "Qty", "Delivered", "Comment"], ["bold"] * 6)
    orders = [
        ("ORD-1001", "Example Trading LLC", "Pallet racking", 4, True, "Delivered on time"),
        ("ORD-1002", "Sample Logistics Co", "Cold room panel", 12, False, "Awaiting customs"),
        ("ORD-1003", "Demo Foods FZE", "Forklift battery", 2, True, "تم التسليم"),
        ("ORD-1004", "Example Trading LLC", "Shrink wrap roll", 150, True, ""),
        ("ORD-1005", "Placeholder Retail", "Barcode scanner", 7, False, "Partial shipment, 3 of 7"),
    ]
    for i, (oid, cust, prod, qty, dlv, com) in enumerate(orders):
        r = 2 + i
        o.set(r, 1, oid, inline=True)
        o.set(r, 2, cust)  # shared string
        o.set(r, 3, prod, inline=(i % 2 == 0))
        o.set(r, 4, qty)
        o.set(r, 5, dlv)
        if com:
            o.set(r, 6, com, inline=True)
            t.probe("inline_string", com)
    t.probe("shared_string", "Sample Logistics Co")
    t.probe("boolean", "TRUE")

    h = wb.sheet("Internal Rates", state="hidden")
    h.row(1, 1, ["Internal rate code", "HIDDEN-RATE-9921"])
    h.row(2, 1, ["Margin floor percent", 0.0731])
    h.row(3, 1, ["Pricing desk owner", "Pricing desk only"])

    a = wb.sheet("المبيعات", rtl=True)
    a.row(1, 1, ["المنطقة", "المبيعات", "النسبة", "ملاحظات"], ["bold"] * 4)
    ar = [("الرياض", 125000, 0.35, "أداء ممتاز"), ("جدة", 98000, 0.27, "نمو مستقر"), ("الدمام", 64500, 0.18, "يحتاج متابعة")]
    for i, (reg, val, pct, note) in enumerate(ar):
        r = 2 + i
        a.row(r, 1, [reg, val, pct, note], ["general", "int", "pct0", "general"])
    a.set(5, 1, "الإجمالي", "bold")
    a.set(5, 2, sum(v for _, v, _, _ in ar), "int", formula="SUM(B2:B4)")
    a.set(5, 3, sum(p for _, _, p, _ in ar), "pct0", formula="SUM(C2:C4)")
    a.set(6, 1, "رمز الفرع")
    a.set(6, 2, "١٢٣٤")
    t.probe("arabic", "يحتاج متابعة")
    t.probe("arabic_digits", "١٢٣٤")
    t.features += ["rtl"]

    v = wb.sheet("Lookup Tables", state="veryHidden")
    v.row(1, 1, ["Lookup key ref", "VERYHIDDEN-LOOKUP-118"])

    wb.save(out)
    record_sheets(t, wb)
    t.ambiguous.append("Sheet names are recorded as level-1 headings and as a text line before each sheet's rows.")
    t.ambiguous.append("Cell truth is the Excel display string (e.g. $15,000.00, 2026-01-15, 42.6%), not the raw value.")
    t.features = sorted(set(t.features))
    return t


def build_xlsx_wide(out: Path, rows: int = 2000) -> Truth:
    t = Truth(lang="en")
    rng = random.Random(42)
    wb = Xlsx()
    s = wb.sheet("Ledger")
    hdr = ["Invoice", "Date", "Customer", "Region", "Product", "Qty", "Unit Price", "Amount", "Discount", "Net", "Status", "Note"]
    s.row(1, 1, hdr, ["bold"] * len(hdr))
    customers = [f"Customer {chr(65 + i)}{j}" for i in range(6) for j in range(5)]
    regions = ["North", "South", "East", "West", "Central"]
    products = ["Racking", "Pallet", "Forklift", "Scanner", "Label roll", "Cold panel", "Crate", "Conveyor"]
    statuses = ["Paid", "Open", "Overdue", "Credited"]
    d0 = dt.date(2025, 1, 1)
    for i in range(rows):
        r = i + 2
        qty = rng.randint(1, 500)
        price = round(rng.uniform(2, 900), 2)
        disc = rng.choice([0, 0.05, 0.1, 0.125, 0.2])
        amount = round(qty * price, 2)
        net = round(amount * (1 - disc), 2)
        s.set(r, 1, f"INV-{100001 + i}", inline=True)
        s.set(r, 2, d0 + dt.timedelta(days=rng.randint(0, 600)), "date")
        s.set(r, 3, rng.choice(customers))
        s.set(r, 4, rng.choice(regions))
        s.set(r, 5, rng.choice(products))
        s.set(r, 6, qty, "int")
        s.set(r, 7, price, "dec2")
        s.set(r, 8, amount, "dec2", formula=f"F{r}*G{r}")
        s.set(r, 9, float(disc), "pct1")
        s.set(r, 10, net, "dec2", formula=f"H{r}*(1-I{r})")
        s.set(r, 11, rng.choice(statuses))
        s.set(r, 12, f"Batch {rng.randint(1, 99)} line {i % 37 + 1}", inline=True)
    wb.save(out)
    record_sheets(t, wb)
    t.features += ["large_sheet"]
    t.probe("large_sheet", f"INV-{100001 + rows - 1}")
    t.ambiguous.append("Amount/Net cached values are rounded to cents in Python before writing; displayed with #,##0.00.")
    t.features = sorted(set(t.features))
    return t


def build_xlsx_merged(out: Path) -> Truth:
    """A report table like EIA's Electric Power Monthly: merged title rows, a two-row header whose first row has
    merged group labels (a group of three columns, a group of two), a label in a whitespace-only cell, a
    section row merged over the full width, a label merged down two rows, then data."""
    t = Truth(lang="en")
    wb = Xlsx()
    s = wb.sheet("Generation")
    # Rows 1-2: titles over the full width (A:H).
    s.set(1, 1, "Table 1. Net Generation by Source, 2026")
    s.merges.append((1, 1, 1, 8))
    s.set(2, 1, "(Thousand Megawatthours)")
    s.merges.append((2, 1, 2, 8))
    # Row 3: group labels. A "Period" label merged down into row 4, a group over B:D and one over F:G.
    s.set(3, 1, "Period")
    s.merges.append((3, 1, 4, 1))
    s.set(3, 2, "Utility Scale")
    s.merges.append((3, 2, 3, 4))
    s.set(3, 5, "Small Scale")
    s.set(3, 6, "Total")
    s.merges.append((3, 6, 3, 7))
    s.set(3, 8, "Share")
    s.merges.append((3, 8, 4, 8))
    # Row 4: the labels under the groups; one is only a line break.
    for c, label in enumerate(["Coal", "Gas", "Solar", "Rooftop", "Utility", "All"], start=2):
        s.set(4, c, label)
    s.set(4, 5, "\n", inline=True)
    # Row 5: a section title over the full width.
    s.set(5, 1, "Annual Totals")
    s.merges.append((5, 1, 5, 8))
    rows = [("2024", 100, 200, 30, 10, 330, 340, 0.4), ("2025", 90, 210, 40, 12, 340, 352, 0.41)]
    for i, (year, *vals) in enumerate(rows):
        r = 6 + i
        s.set(r, 1, year, inline=True)
        for c, v in enumerate(vals, start=2):
            s.set(r, c, v, "pct1" if c == 8 else "int")
    wb.save(out)
    record_sheets(t, wb)
    t.features += ["merged_cells"]
    t.probe("merged_cells", "Utility Scale")
    t.features = sorted(set(t.features))
    return t


# ====================================================================== PPTX


def build_pptx(out: Path) -> Truth:
    from pptx import Presentation
    from pptx.util import Emu, Inches, Pt

    t = Truth(lang="en")
    prs = Presentation()
    layouts = prs.slide_layouts

    def notes(slide, text, record=True):
        slide.notes_slide.notes_text_frame.text = text
        if record:
            t.notes.append(text)
            t.probe("speaker_notes", text)

    def title(slide, text, rtl=False):
        slide.shapes.title.text = text
        if rtl:
            _rtl(slide.shapes.title.text_frame.paragraphs[0])
        t.headings.append([1, text])
        t.text.append(text)
        t.probe("slide_title", text)

    def _rtl(p):
        ppr = p._p.get_or_add_pPr()
        ppr.set("rtl", "1")
        ppr.set("algn", "r")

    # 1. Title slide
    s1 = prs.slides.add_slide(layouts[0])
    title(s1, "Example Trading LLC")
    s1.placeholders[1].text = "Annual Review 2026"
    t.text.append("Annual Review 2026")
    t.probe("subtitle", "Annual Review 2026")
    notes(s1, "Welcome everyone and introduce the agenda for the review.")

    # 2. Bullets with levels
    s2 = prs.slides.add_slide(layouts[1])
    title(s2, "Strategic Priorities")
    body = s2.placeholders[1].text_frame
    items = [
        (0, "Grow regional distribution"),
        (1, "Open two new hubs"),
        (1, "Expand the cold-chain fleet"),
        (2, "Twelve refrigerated trucks"),
        (0, "Improve customer service"),
        (1, "Response time under 4 hours"),
    ]
    for i, (lvl, txt) in enumerate(items):
        p = body.paragraphs[0] if i == 0 else body.add_paragraph()
        p.text = txt
        p.level = lvl
        t.text.append(txt)
        t.lists.append(txt)
        t.probe("nested_list" if lvl else "list", txt)
    notes(s2, "Emphasise the cold-chain investment and the hub timeline.")

    # 3. Table (with a merged cell)
    s3 = prs.slides.add_slide(layouts[5])
    title(s3, "Revenue by Region")
    rows = [
        ["Region", "2025", "2026", "Change"],
        ["North", "4.2M", "4.9M", "+16.7%"],
        ["South", "3.1M", "3.4M", "+9.7%"],
        ["Total", "7.3M", "8.3M", "+13.7%"],
        ["Figures in USD, unaudited", "", "", ""],
    ]
    gf = s3.shapes.add_table(len(rows), 4, Inches(0.8), Inches(1.8), Inches(8.4), Inches(3.0))
    tbl = gf.table
    for r, row in enumerate(rows):
        for c, v in enumerate(row):
            if v:
                tbl.cell(r, c).text = v
    tbl.cell(4, 0).merge(tbl.cell(4, 3))
    t.tables.append(rows)
    for row in rows:
        t.text.append(" | ".join(row).strip())
        for v in row:
            if v:
                t.probe("table", v)
    t.features += ["merged_cells"]

    # 4. Text boxes out of XML order + a group shape
    s4 = prs.slides.add_slide(layouts[5])
    title(s4, "Operating Model")
    boxes = {  # name: (left, top, text)
        "A": (0.6, 1.6, "Step 1: Receive orders"),
        "B": (0.6, 2.8, "Step 2: Pick and pack"),
        "C": (5.2, 2.8, "Step 3: Dispatch"),
        "D": (0.6, 4.0, "Step 4: Invoice and follow up"),
    }
    made = {}
    for name in ("D", "C", "A", "B"):  # deliberately not reading order
        left, top, txt = boxes[name]
        tb = s4.shapes.add_textbox(Inches(left), Inches(top), Inches(4.0), Inches(0.6))
        tb.text_frame.text = txt
        made[name] = tb
    grp = s4.shapes.add_group_shape()
    g1 = grp.shapes.add_textbox(Inches(0.6), Inches(5.4), Inches(4.0), Inches(0.6))
    g1.text_frame.text = "Hub: Warehouse"
    g2 = grp.shapes.add_textbox(Inches(5.2), Inches(5.4), Inches(4.0), Inches(0.6))
    g2.text_frame.text = "Hub: Fleet"
    # Move the title to the end of the shape tree too: order must come from position.
    sp_tree = s4.shapes._spTree
    title_el = s4.shapes.title._element
    sp_tree.remove(title_el)
    sp_tree.append(title_el)
    for name in "ABCD":
        t.text.append(boxes[name][2])
        t.probe("reading_order", boxes[name][2])
    t.text += ["Hub: Warehouse", "Hub: Fleet"]
    t.probe("group_shape", "Hub: Warehouse")
    t.probe("group_shape", "Hub: Fleet")
    t.ambiguous.append("Slide 4: reading order is by shape position (top-to-bottom, then left-to-right); the title shape is last in the XML.")

    # 5. Hidden slide
    s5 = prs.slides.add_slide(layouts[1])
    s5.shapes.title.text = "Draft Pricing Proposal"
    s5.placeholders[1].text = "HIDDEN-SLIDE-3390 do not present"
    s5.notes_slide.notes_text_frame.text = "HIDDEN-NOTES-8812"
    s5._element.set("show", "0")
    for x in ("Draft Pricing Proposal", "HIDDEN-SLIDE-3390", "HIDDEN-NOTES-8812"):
        t.hidden("hidden_slide", x)

    # 6. Arabic slide
    s6 = prs.slides.add_slide(layouts[1])
    title(s6, "الأهداف الاستراتيجية", rtl=True)
    body = s6.placeholders[1].text_frame
    ar_items = ["زيادة الحصة السوقية بنسبة ١٥٪", "إطلاق ثلاث خدمات رقمية جديدة", "تدريب ٢٠٠ موظف بحلول ٢٠٢٧"]
    for i, txt in enumerate(ar_items):
        p = body.paragraphs[0] if i == 0 else body.add_paragraph()
        p.text = txt
        _rtl(p)
        t.text.append(txt)
        t.lists.append(txt)
        t.probe("arabic", txt)
    notes(s6, "التركيز على التحول الرقمي في جميع الفروع.")
    t.features += ["rtl", "arabic_digits"]

    # 7. Picture containing text
    s7 = prs.slides.add_slide(layouts[5])
    title(s7, "Targets Snapshot")
    img_lines = ["Q3 TARGET 12,500 UNITS", "APPROVED BY THE BOARD"]
    s7.shapes.add_picture(io.BytesIO(text_png(img_lines)), Inches(1.0), Inches(1.8), width=Inches(8.0))
    cap = s7.shapes.add_textbox(Inches(1.0), Inches(5.6), Inches(8.0), Inches(0.6))
    cap.text_frame.text = "Figure: target board photographed in March"
    t.text.append("Figure: target board photographed in March")
    t.image_text += img_lines
    t.features += ["image_ocr"]

    prs.core_properties.title = "Annual Review 2026"
    prs.core_properties.author = "Example Author"
    prs.save(out)
    t.ambiguous.append("Speaker notes are not part of `text`; they are in `notes` (scored as notes recall).")
    t.features = sorted(set(t.features))
    return t


# ====================================================================== LibreOffice variants

LO_FILTERS = {".docx": "docx:MS Word 2007 XML", ".xlsx": "xlsx:Calc MS Excel 2007 XML", ".pptx": "pptx:Impress MS PowerPoint 2007 XML"}


def find_soffice() -> list[str] | None:
    for c in ("soffice", "libreoffice", "/Applications/LibreOffice.app/Contents/MacOS/soffice"):
        p = shutil.which(c) or (c if Path(c).exists() else None)
        if p:
            return [p]
    if shutil.which("docker"):
        # samples/arabic/producers toolbox only ships Writer: good enough for DOCX only.
        return None
    return None


def lo_roundtrip(src: Path, dst: Path, soffice: list[str]) -> bool:
    with tempfile.TemporaryDirectory() as tmp:
        tmpdir = Path(tmp)
        cmd = soffice + [
            f"-env:UserInstallation=file://{tmpdir / 'profile'}",
            "--headless", "--norestore", "--convert-to", LO_FILTERS[src.suffix], "--outdir", str(tmpdir / "out"), str(src),
        ]
        res = subprocess.run(cmd, capture_output=True, text=True, timeout=300)
        produced = tmpdir / "out" / src.name
        if res.returncode != 0 or not produced.exists():
            print(f"  ! LibreOffice failed for {src.name}: {res.stderr.strip()[:200]}", file=sys.stderr)
            return False
        shutil.copyfile(produced, dst)
    return True


# ====================================================================== main

DOCS = {
    "docx-features.docx": build_docx_features,
    "docx-form.docx": build_docx_form,
    "docx-letter-ar.docx": build_docx_letter_ar,
    "xlsx-features.xlsx": build_xlsx_features,
    "xlsx-wide.xlsx": build_xlsx_wide,
    "xlsx-merged.xlsx": build_xlsx_merged,
    "pptx-features.pptx": build_pptx,
}
NO_LO = {"xlsx-wide.xlsx", "xlsx-merged.xlsx"}  # keep the committed size down; the wide sheet is about speed


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", type=Path, default=HERE)
    ap.add_argument("--no-lo", action="store_true", help="skip LibreOffice round-trip variants")
    ap.add_argument("--only", action="append", default=[], help="build only this document (repeatable)")
    args = ap.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    soffice = None if args.no_lo else find_soffice()
    if not args.no_lo and soffice is None:
        print("LibreOffice (soffice) not found: skipping the -lo variants", file=sys.stderr)
    for name, fn in DOCS.items():
        if args.only and name not in args.only:
            continue
        path = args.out / name
        truth = fn(path)
        truth.dump(path.with_name(path.stem + ".truth.json"))
        print(f"{name:24s} {path.stat().st_size / 1024:8.1f} KB  features: {', '.join(truth.features)}")
        if soffice and name not in NO_LO:
            lo = path.with_name(f"{path.stem}-lo{path.suffix}")
            if lo_roundtrip(path, lo, soffice):
                print(f"{lo.name:24s} {lo.stat().st_size / 1024:8.1f} KB  (LibreOffice round trip)")


if __name__ == "__main__":
    main()
