using System.Globalization;
using DocumentFormat.OpenXml;
using DocumentFormat.OpenXml.Packaging;
using DocumentFormat.OpenXml.Wordprocessing;

// Open XML SDK, DOM style: the document is built in memory and saved.
static class DocxWriter
{
    public static void Run(int rows, string outPath)
    {
        var inv = CultureInfo.InvariantCulture;
        using var doc = WordprocessingDocument.Create(outPath, WordprocessingDocumentType.Document);
        var main = doc.AddMainDocumentPart();
        var body = new Body();
        main.Document = new Document(body);
        for (int i = 0; i < rows; i++)
        {
            if (i % 200 == 0)
            {
                body.Append(new Paragraph(new ParagraphProperties(new ParagraphStyleId { Val = "Heading1" }), new Run(new Text($"Section {i}"))));
                var t = new Table(new TableProperties(new TableBorders(
                    new TopBorder { Val = BorderValues.Single }, new BottomBorder { Val = BorderValues.Single },
                    new LeftBorder { Val = BorderValues.Single }, new RightBorder { Val = BorderValues.Single },
                    new InsideHorizontalBorder { Val = BorderValues.Single }, new InsideVerticalBorder { Val = BorderValues.Single })));
                for (int r = 0; r < 20; r++)
                {
                    var tr = new TableRow();
                    for (int c = 0; c < 5; c++) tr.Append(new TableCell(new Paragraph(new Run(new Text($"r{r}c{c}")))));
                    t.Append(tr);
                }
                body.Append(t);
            }
            if (i % 2 == 0)
                body.Append(new Paragraph(
                    new Run(new Text($"{W.Name(i)} paid {W.Amount(i).ToString("F2", inv)} on time. ") { Space = SpaceProcessingModeValues.Preserve }),
                    new Run(new RunProperties(new Bold()), new Text("Bold part."))));
            else
                body.Append(new Paragraph(new Run(new Text(W.Arabic(i)))));
        }
        main.Document.Save();
    }
}
