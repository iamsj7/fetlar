# /// script
# requires-python = ">=3.12"
# dependencies = ["xlwt>=1.3.0"]
# ///
"""Build the synthetic .xls (Excel 97-2003) fixtures used by tests/xls.rs. All content is fictional.

    uv run --no-project --with xlwt python make_xls.py     # or: uv run make_xls.py

xlwt writes the workbook; this script then patches a few records by hand for what xlwt cannot write:
cached formula results (xlwt stores 0), a formula with a text result (FORMULA + STRING), a FILEPASS record
(an encrypted workbook) and a stream cut off in the middle of a record.
"""

import datetime as dt
import struct
import sys
from pathlib import Path

import xlwt
from xlwt.CompoundDoc import XlsDoc

OUT = Path(__file__).resolve().parent


def records(biff: bytes):
    """(offset, id, data) of each BIFF record."""
    pos = 0
    while pos + 4 <= len(biff):
        rid, ln = struct.unpack_from("<HH", biff, pos)
        yield pos, rid, biff[pos + 4 : pos + 4 + ln]
        pos += 4 + ln


def rec(rid: int, data: bytes) -> bytes:
    return struct.pack("<HH", rid, len(data)) + data


def patch_formulas(biff: bytes, results: dict) -> bytes:
    """Replace the cached result of FORMULA records. results[(row, col)] is 8 result bytes, or
    (8 bytes, text) for a text result, which adds the STRING record Excel writes after the formula."""
    out, pos = bytearray(), 0
    for off, rid, data in records(biff):
        out += biff[pos:off]
        end = off + 4 + len(data)
        pos = end
        if rid == 0x0006:
            row, col = struct.unpack_from("<HH", data)
            if (row, col) in results:
                r = results[(row, col)]
                text = None
                if isinstance(r, tuple):
                    r, text = r
                out += rec(0x0006, data[:6] + r + data[14:])
                if text is not None:
                    out += rec(0x0207, struct.pack("<HB", len(text), 1) + text.encode("utf-16-le"))
                continue
        out += biff[off:end]
    out += biff[pos:]
    return fix_offsets(bytes(out))


def fix_offsets(biff: bytes) -> bytes:
    """Point each BOUNDSHEET at its sheet's BOF again after records were added or moved."""
    bofs = [o for o, rid, d in records(biff) if rid == 0x0809 and struct.unpack_from("<H", d, 2)[0] == 0x10]
    out = bytearray(biff)
    k = 0
    for off, rid, data in records(biff):
        if rid == 0x0085:
            struct.pack_into("<I", out, off + 4, bofs[k])
            k += 1
    return bytes(out)


def num(v: float) -> bytes:
    return struct.pack("<d", v)


STR = bytes([0, 0, 0, 0, 0, 0, 0xFF, 0xFF])  # the result is in the STRING record that follows
def boolean(v: int) -> bytes:
    return bytes([1, 0, v, 0, 0, 0, 0xFF, 0xFF])
def error(code: int) -> bytes:
    return bytes([2, 0, code, 0, 0, 0, 0xFF, 0xFF])


def insert_filepass(biff: bytes) -> bytes:
    """A FILEPASS record right after the workbook BOF: what an encrypted workbook has."""
    first = 4 + struct.unpack_from("<H", biff, 2)[0]
    return fix_offsets(biff[:first] + rec(0x002F, struct.pack("<HHH", 0, 0x0001, 0x0001) + bytes(48)) + biff[first:])


def save(name: str, biff: bytes) -> None:
    XlsDoc().save(str(OUT / name), biff)


def date_style(fmt: str):
    return xlwt.easyxf(num_format_str=fmt)


def basic() -> None:
    wb = xlwt.Workbook(encoding="utf-8")
    ws = wb.add_sheet("Sales")
    ws.write(0, 0, "Item")
    ws.write(0, 1, "Qty")
    ws.write(0, 2, "Price OMR")
    ws.write(0, 3, "Share")
    ws.write(0, 4, "Date")
    rows = [("Dates", 1234567.891, 12.5, 0.256), ("مسقط", 42, 0.375, 0.5), ("Salalah", 7, 1000, 1.0)]
    for i, (name, q, p, s) in enumerate(rows, start=1):
        ws.write(i, 0, name)
        ws.write(i, 1, q, xlwt.easyxf(num_format_str="#,##0.00"))
        ws.write(i, 2, p, xlwt.easyxf(num_format_str="0.000"))
        ws.write(i, 3, s, xlwt.easyxf(num_format_str="0.0%"))
        ws.write(i, 4, dt.date(2024, 3, 9 + i), date_style("DD/MM/YYYY"))
    ws.write(4, 0, "Total")
    ws.write(4, 1, xlwt.Formula("SUM(B2:B4)"), xlwt.easyxf(num_format_str="#,##0.00"))  # cached 1234616.891
    ws.write(5, 0, xlwt.Formula('"x"&"y"'))  # cached text
    ws.write(5, 1, xlwt.Formula("1=1"))  # cached TRUE
    ws.write(5, 2, xlwt.Formula("1/0"))  # cached #DIV/0!
    ws.write_merge(7, 7, 0, 2, "Merged title")
    ws.write(8, 0, "Secret row")  # hidden below
    ws.row(8).hidden = True
    ws.write(9, 0, "Visible after hidden row")
    ws.write(9, 5, "hidden column value")
    ws.col(5).hidden = True
    ws.write(10, 0, True)
    h = wb.add_sheet("Hidden sheet")
    h.write(0, 0, "hidden data")
    h.write(0, 1, "more")
    h.write(1, 0, "x")
    h.write(1, 1, "y")
    h.visibility = 1
    v = wb.add_sheet("Very hidden")
    v.write(0, 0, "very hidden data")
    v.write(0, 1, "more")
    v.write(1, 0, "x")
    v.write(1, 1, "y")
    v.visibility = 2
    biff = patch_formulas(
        wb.get_biff_data(),
        {
            (4, 1): num(1234616.891),
            (5, 0): (STR, "xy"),
            (5, 1): boolean(1),
            (5, 2): error(0x07),
        },
    )
    save("basic.xls", biff)
    save("truncated-record.xls", biff[: len(biff) // 2 + 1])
    save("encrypted.xls", insert_filepass(biff))


def dates() -> None:
    for name, flag in (("dates-1900.xls", 0), ("dates-1904.xls", 1)):
        wb = xlwt.Workbook(encoding="utf-8")
        wb.dates_1904 = flag
        ws = wb.add_sheet("Dates")
        ws.write(0, 0, "When")
        ws.write(0, 1, "Format")
        for i, (d, f) in enumerate(
            [
                (dt.date(2024, 2, 29), "YYYY-MM-DD"),
                (dt.date(2000, 1, 1), "D MMMM YYYY"),
                (dt.datetime(2024, 3, 9, 13, 45, 30), "DD/MM/YYYY HH:MM:SS"),
                (dt.time(6, 5), "HH:MM"),
            ],
            start=1,
        ):
            ws.write(i, 0, d, date_style(f))
            ws.write(i, 1, f)
        wb.save(str(OUT / name))


def long_sst() -> None:
    """More shared strings than fit one record, with strings cut by CONTINUE records in the middle:
    8-bit and UTF-16, Arabic, and strings that change width inside one string."""
    wb = xlwt.Workbook(encoding="utf-8")
    ws = wb.add_sheet("Long")
    ws.write(0, 0, "n")
    ws.write(0, 1, "text")
    for i in range(1, 1201):
        ws.write(i, 0, i)
        if i % 3 == 0:
            s = f"سطر رقم {i} " + "مرحبا بالعالم " * 5
        elif i % 3 == 1:
            s = f"row {i} " + "lorem ipsum dolor " * 4
        else:
            s = f"row {i} " + "abc " * 10 + "é" * 10 + " end"
        ws.write(i, 1, s)
    wb.save(str(OUT / "long-sst.xls"))


def rich() -> None:
    wb = xlwt.Workbook(encoding="utf-8")
    ws = wb.add_sheet("Rich")
    bold = xlwt.Font()
    bold.bold = True
    plain = xlwt.Font()
    ws.write(0, 0, "Label")
    ws.write(0, 1, "Value")
    ws.write_rich_text(1, 0, (("Bold ", bold), ("and plain", plain)))
    ws.write_rich_text(2, 0, (("خط ", bold), ("عادي", plain)))
    ws.write(1, 1, "after")
    ws.write(2, 1, "after too")
    wb.save(str(OUT / "rich.xls"))


def empty() -> None:
    wb = xlwt.Workbook(encoding="utf-8")
    wb.add_sheet("Empty")
    wb.save(str(OUT / "empty.xls"))


def formats() -> None:
    """Number formats beside each other: the displayed text must match what Excel shows."""
    wb = xlwt.Workbook(encoding="utf-8")
    ws = wb.add_sheet("Formats")
    cases = [
        (1234.5, "General"),
        (1234.5, "0"),
        (1234.5, "0.00"),
        (1234567.891, "#,##0"),
        (-1234567.891, "#,##0.00"),
        (0.256, "0%"),
        (0.256, "0.00%"),
        (12.5, "0.000"),
        (12.5, '"OMR" 0.000'),
        (1234.5, '#,##0.00_);(#,##0.00)'),
        (-1234.5, '#,##0.00_);(#,##0.00)'),
        (0.5, "# ?/?"),
        (12345.678, "0.00E+00"),
        (45000, "DD-MMM-YY"),
        (7, "000"),
    ]
    ws.write(0, 0, "value")
    ws.write(0, 1, "format")
    ws.write(0, 2, "shown")
    for i, (v, f) in enumerate(cases, start=1):
        ws.write(i, 0, v)
        ws.write(i, 1, f)
        ws.write(i, 2, v, xlwt.easyxf(num_format_str=f))
    wb.save(str(OUT / "formats.xls"))


def merged() -> None:
    """Merged cells: a title over four columns, a group label over two, a label down two rows."""
    wb = xlwt.Workbook(encoding="utf-8")
    ws = wb.add_sheet("Merged")
    ws.write_merge(0, 0, 0, 3, "Quarterly report")
    ws.write_merge(1, 2, 0, 0, "Region")
    ws.write_merge(1, 1, 1, 2, "Units")
    ws.write(1, 3, "Share")
    ws.write(2, 1, "Q1")
    ws.write(2, 2, "Q2")
    ws.write(2, 3, "Of total")
    ws.write(3, 0, "North")
    ws.write(3, 1, 10)
    ws.write(3, 2, 12)
    ws.write(3, 3, 0.4)
    ws.write(4, 0, "South")
    ws.write(4, 1, 15)
    ws.write(4, 2, 18)
    ws.write(4, 3, 0.6)
    wb.save(str(OUT / "merged.xls"))


if __name__ == "__main__":
    basic()
    dates()
    long_sst()
    rich()
    empty()
    formats()
    merged()
    print("wrote", len(list(OUT.glob("*.xls"))), "files to", OUT, file=sys.stderr)
