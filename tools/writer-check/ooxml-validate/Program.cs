// Validates .docx, .xlsx and .pptx files against the Office Open XML schemas and semantic rules, using
// Microsoft's Open XML SDK (the rules Office applies when it decides a file needs repair).
//
// Usage: OoxmlValidate <file>...
// Prints one JSON object per file: {"file", "ok", "errors": [{"part", "path", "type", "id", "description"}]}.
// Exit code: 0 when every file is valid, 1 when any file has errors, 2 when a file cannot be opened.

using System.Text.Json;
using DocumentFormat.OpenXml;
using DocumentFormat.OpenXml.Packaging;
using DocumentFormat.OpenXml.Validation;

const int MaxErrors = 200;
var exit = 0;
var json = new JsonSerializerOptions { Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

foreach (var file in args)
{
    try
    {
        using OpenXmlPackage pkg = Path.GetExtension(file).ToLowerInvariant() switch
        {
            ".docx" or ".docm" or ".dotx" or ".dotm" => WordprocessingDocument.Open(file, false),
            ".xlsx" or ".xlsm" or ".xltx" or ".xltm" => SpreadsheetDocument.Open(file, false),
            ".pptx" or ".pptm" or ".potx" or ".potm" => PresentationDocument.Open(file, false),
            _ => throw new ArgumentException("not a .docx, .xlsx or .pptx file"),
        };
        var validator = new OpenXmlValidator(FileFormatVersions.Microsoft365) { MaxNumberOfErrors = MaxErrors };
        var errors = validator.Validate(pkg).Select(e => new
        {
            part = e.Part?.Uri.ToString(),
            path = e.Path?.XPath,
            type = e.ErrorType.ToString(),
            id = e.Id,
            description = e.Description,
        }).ToList();
        if (errors.Count > 0) exit = Math.Max(exit, 1);
        Console.WriteLine(JsonSerializer.Serialize(new { file, ok = errors.Count == 0, errors }, json));
    }
    catch (Exception ex)
    {
        exit = 2;
        var errors = new[] { new { part = (string?)null, path = (string?)null, type = "Package", id = ex.GetType().Name, description = ex.Message } };
        Console.WriteLine(JsonSerializer.Serialize(new { file, ok = false, errors }, json));
    }
}
return exit;
