using System.Globalization;
using DocumentFormat.OpenXml;
using DocumentFormat.OpenXml.Packaging;
using DocumentFormat.OpenXml.Spreadsheet;

// Open XML SDK, SAX style: OpenXmlWriter streams the worksheet part element by element.
static class XlsxSax
{
    public static void Run(int rows, string outPath)
    {
        var inv = CultureInfo.InvariantCulture;
        using var doc = SpreadsheetDocument.Create(outPath, SpreadsheetDocumentType.Workbook);
        var wb = doc.AddWorkbookPart();
        var styles = wb.AddNewPart<WorkbookStylesPart>();
        styles.Stylesheet = new Stylesheet(
            new NumberingFormats(new NumberingFormat { NumberFormatId = 164, FormatCode = "#,##0.00" },
                                 new NumberingFormat { NumberFormatId = 165, FormatCode = "dd/mm/yyyy" }),
            new Fonts(new Font()),
            new Fills(new Fill(new PatternFill { PatternType = PatternValues.None }), new Fill(new PatternFill { PatternType = PatternValues.Gray125 })),
            new Borders(new Border()),
            new CellStyleFormats(new CellFormat()),
            new CellFormats(new CellFormat(),
                            new CellFormat { NumberFormatId = 164, ApplyNumberFormat = true },
                            new CellFormat { NumberFormatId = 165, ApplyNumberFormat = true }));
        styles.Stylesheet.Save();
        var ws = wb.AddNewPart<WorksheetPart>();
        using (var w = OpenXmlWriter.Create(ws))
        {
            w.WriteStartElement(new Worksheet());
            w.WriteStartElement(new SheetViews());
            w.WriteElement(new SheetView { RightToLeft = true, WorkbookViewId = 0 });
            w.WriteEndElement();
            w.WriteStartElement(new SheetData());
            Cell S(string s) => new() { DataType = CellValues.InlineString, InlineString = new InlineString(new Text(s)) };
            Cell N(string v, uint style = 0) => new() { CellValue = new CellValue(v), StyleIndex = style };
            w.WriteStartElement(new Row());
            foreach (var h in W.Head) w.WriteElement(S(h));
            w.WriteEndElement();
            var epoch = new DateTime(1899, 12, 30);
            for (int i = 0; i < rows; i++)
            {
                w.WriteStartElement(new Row());
                w.WriteElement(N(i.ToString(inv)));
                w.WriteElement(S(W.Name(i)));
                w.WriteElement(S(W.Arabic(i)));
                w.WriteElement(N(W.Amount(i).ToString("R", inv), 1));
                w.WriteElement(N(((int)(new DateTime(2026, i % 12 + 1, i % 28 + 1) - epoch).TotalDays).ToString(inv), 2));
                w.WriteElement(new Cell { DataType = CellValues.Boolean, CellValue = new CellValue(i % 2 == 0 ? "1" : "0") });
                w.WriteEndElement();
            }
            w.WriteEndElement(); // sheetData
            w.WriteEndElement(); // worksheet
        }
        wb.Workbook = new Workbook(new Sheets(new Sheet { Id = wb.GetIdOfPart(ws), SheetId = 1, Name = "Sheet1" }));
        wb.Workbook.Save();
    }
}
