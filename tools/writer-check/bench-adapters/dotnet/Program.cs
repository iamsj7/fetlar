// dotnet WriterBench.dll <openxml-sax|closedxml|openxml-docx|csvhelper|version> <rows> <out>
using System.Globalization;
using System.Text;
using ClosedXML.Excel;
using CsvHelper;

var inv = CultureInfo.InvariantCulture;
if (args[0] == "case-xlsx-closedxml") return CaseXlsxClosed.Run(args[1], args[2]);
if (args[0] == "version")
{
    string V(Type t) => t.Assembly.GetCustomAttributes(typeof(System.Reflection.AssemblyInformationalVersionAttribute), false)
        .Cast<System.Reflection.AssemblyInformationalVersionAttribute>().First().InformationalVersion.Split('+')[0];
    Console.WriteLine($"{{\"open-xml-sdk\":\"{V(typeof(DocumentFormat.OpenXml.Packaging.SpreadsheetDocument))}\",\"closedxml\":\"{V(typeof(XLWorkbook))}\",\"csvhelper\":\"{V(typeof(CsvWriter))}\",\"dotnet\":\"{Environment.Version}\"}}");
    return 0;
}
int rows = int.Parse(args[1]);
string outPath = args[2];
switch (args[0])
{
    case "openxml-sax": XlsxSax.Run(rows, outPath); break;
    case "openxml-docx": DocxWriter.Run(rows, outPath); break;
    case "closedxml": Closed(); break;
    case "csvhelper": Csv(); break;
    default: Console.Error.WriteLine("unknown writer"); return 2;
}
return 0;

void Closed()
{
    using var wb = new XLWorkbook();
    var ws = wb.AddWorksheet("Sheet1");
    ws.RightToLeft = true;
    ws.Column(4).Style.NumberFormat.Format = "#,##0.00";
    ws.Column(5).Style.NumberFormat.Format = "dd/mm/yyyy";
    for (int c = 0; c < W.Head.Length; c++) ws.Cell(1, c + 1).Value = W.Head[c];
    for (int i = 0; i < rows; i++)
    {
        int r = i + 2;
        ws.Cell(r, 1).Value = i;
        ws.Cell(r, 2).Value = W.Name(i);
        ws.Cell(r, 3).Value = W.Arabic(i);
        ws.Cell(r, 4).Value = W.Amount(i);
        ws.Cell(r, 5).Value = new DateTime(2026, i % 12 + 1, i % 28 + 1);
        ws.Cell(r, 6).Value = i % 2 == 0;
    }
    wb.SaveAs(outPath);
}

void Csv()
{
    using var sw = new StreamWriter(outPath, false, new UTF8Encoding(true), 1 << 20);
    using var csv = new CsvWriter(sw, inv);
    foreach (var h in W.Head) csv.WriteField(h);
    csv.NextRecord();
    for (int i = 0; i < rows; i++)
    {
        csv.WriteField(i);
        csv.WriteField(W.Name(i));
        csv.WriteField(W.Arabic(i));
        csv.WriteField(W.Amount(i).ToString("F2", inv));
        csv.WriteField($"2026-{i % 12 + 1:00}-{i % 28 + 1:00}");
        csv.WriteField(i % 2 == 0 ? "true" : "false");
        csv.NextRecord();
    }
}
