using System.Text.Json;
using ClosedXML.Excel;

// ClosedXML mapping of the xlsx case schema (public API only). Exit 3: unsupported.
static class CaseXlsxClosed
{
    sealed class No : Exception { public No(string m) : base(m) { } }

    static XLColor C(string rgb) => XLColor.FromHtml("#" + rgb);
    static XLBorderStyleValues B(string s) => s switch
    {
        "thin" => XLBorderStyleValues.Thin, "medium" => XLBorderStyleValues.Medium, "dashed" => XLBorderStyleValues.Dashed,
        "dotted" => XLBorderStyleValues.Dotted, "thick" => XLBorderStyleValues.Thick, "double" => XLBorderStyleValues.Double,
        _ => XLBorderStyleValues.Hair,
    };

    public static int Run(string casePath, string outPath)
    {
        try { Build(JsonDocument.Parse(File.ReadAllText(casePath)).RootElement, outPath); return 0; }
        catch (No e) { Console.Error.WriteLine(e.Message); return 3; }
    }

    static bool Has(JsonElement e, string k) => e.ValueKind == JsonValueKind.Object && e.TryGetProperty(k, out var v) && v.ValueKind != JsonValueKind.Null;
    static JsonElement P(JsonElement e, string k) => e.GetProperty(k);

    static void Build(JsonElement kase, string outPath)
    {
        using var wb = new XLWorkbook();
        foreach (var sh in P(kase, "sheets").EnumerateArray())
        {
            var ws = wb.AddWorksheet(P(sh, "name").GetString()!);
            if (Has(sh, "rtl") && P(sh, "rtl").GetBoolean()) ws.RightToLeft = true;
            if (Has(sh, "freeze")) { var f = P(sh, "freeze"); if (f[0].GetInt32() > 0) ws.SheetView.FreezeRows(f[0].GetInt32()); if (f[1].GetInt32() > 0) ws.SheetView.FreezeColumns(f[1].GetInt32()); }
            if (Has(sh, "cols")) { int i = 1; foreach (var c in P(sh, "cols").EnumerateArray()) { if (Has(c, "width")) ws.Column(i).Width = P(c, "width").GetDouble(); i++; } }
            if (Has(sh, "hidden_cols")) foreach (var c in P(sh, "hidden_cols").EnumerateArray()) ws.Column(c.GetInt32() + 1).Hide();
            int r = 1;
            foreach (var row in P(sh, "rows").EnumerateArray())
            {
                int c = 1;
                foreach (var cell in row.EnumerateArray())
                {
                    var x = ws.Cell(r, c);
                    var t = Has(cell, "t") ? P(cell, "t").GetString() : "";
                    var v = Has(cell, "v") ? P(cell, "v") : default;
                    string text = Has(cell, "v") && v.ValueKind == JsonValueKind.String ? v.GetString()! : "";
                    if (t == "error" && !Has(cell, "f")) throw new No("error values");
                    if (Has(cell, "f")) x.FormulaA1 = P(cell, "f").GetString()!;
                    else if (t == "date") x.Value = DateTime.Parse(text, null, System.Globalization.DateTimeStyles.None);
                    else if (Has(cell, "v")) switch (v.ValueKind)
                    {
                        case JsonValueKind.True: x.Value = true; break;
                        case JsonValueKind.False: x.Value = false; break;
                        case JsonValueKind.Number: x.Value = v.GetDouble(); break;
                        default: x.Value = text; break;
                    }
                    var st = Has(cell, "style") ? P(cell, "style") : default;
                    if (Has(cell, "bold") && P(cell, "bold").GetBoolean()) x.Style.Font.Bold = true;
                    if (Has(st, "font"))
                    {
                        var f = P(st, "font");
                        if (Has(f, "bold")) x.Style.Font.Bold = true;
                        if (Has(f, "italic")) x.Style.Font.Italic = true;
                        if (Has(f, "underline")) x.Style.Font.Underline = P(f, "underline").GetString() == "double" ? XLFontUnderlineValues.Double : XLFontUnderlineValues.Single;
                        if (Has(f, "strike")) x.Style.Font.Strikethrough = true;
                        if (Has(f, "size")) x.Style.Font.FontSize = P(f, "size").GetDouble();
                        if (Has(f, "name")) x.Style.Font.FontName = P(f, "name").GetString()!;
                        if (Has(f, "color")) x.Style.Font.FontColor = C(P(f, "color").GetString()!);
                    }
                    if (Has(st, "fill")) x.Style.Fill.BackgroundColor = C(P(st, "fill").GetString()!);
                    if (Has(st, "border"))
                    {
                        var b = P(st, "border");
                        foreach (var side in new[] { "left", "right", "top", "bottom" })
                        {
                            var d = Has(b, side) ? P(b, side) : Has(b, "all") ? P(b, "all") : default;
                            if (!Has(d, "style")) continue;
                            var bs = B(P(d, "style").GetString()!);
                            var col = Has(d, "color") ? C(P(d, "color").GetString()!) : XLColor.Black;
                            switch (side)
                            {
                                case "left": x.Style.Border.LeftBorder = bs; x.Style.Border.LeftBorderColor = col; break;
                                case "right": x.Style.Border.RightBorder = bs; x.Style.Border.RightBorderColor = col; break;
                                case "top": x.Style.Border.TopBorder = bs; x.Style.Border.TopBorderColor = col; break;
                                default: x.Style.Border.BottomBorder = bs; x.Style.Border.BottomBorderColor = col; break;
                            }
                        }
                    }
                    if (Has(st, "align"))
                    {
                        var al = P(st, "align");
                        if (Has(al, "h")) x.Style.Alignment.Horizontal = P(al, "h").GetString() switch { "left" => XLAlignmentHorizontalValues.Left, "right" => XLAlignmentHorizontalValues.Right, "center_across" => XLAlignmentHorizontalValues.CenterContinuous, _ => XLAlignmentHorizontalValues.Center };
                        if (Has(al, "v")) x.Style.Alignment.Vertical = P(al, "v").GetString() switch { "top" => XLAlignmentVerticalValues.Top, "bottom" => XLAlignmentVerticalValues.Bottom, _ => XLAlignmentVerticalValues.Center };
                        if (Has(al, "wrap")) x.Style.Alignment.WrapText = true;
                        if (Has(al, "indent")) x.Style.Alignment.Indent = P(al, "indent").GetInt32();
                        if (Has(al, "rotation")) x.Style.Alignment.TextRotation = P(al, "rotation").ValueKind == JsonValueKind.String ? 255 : P(al, "rotation").GetInt32();
                        if (Has(al, "shrink")) x.Style.Alignment.ShrinkToFit = true;
                        if (Has(al, "rtl")) x.Style.Alignment.ReadingOrder = XLAlignmentReadingOrderValues.RightToLeft;
                    }
                    if (text.Contains('\n')) x.Style.Alignment.WrapText = true;
                    if (Has(cell, "fmt")) x.Style.NumberFormat.Format = P(cell, "fmt").GetString()!;
                    else if (t == "date") x.Style.NumberFormat.Format = "yyyy-mm-dd";
                    if (Has(cell, "link"))
                    {
                        var l = P(cell, "link");
                        x.SetHyperlink(Has(l, "url") ? new XLHyperlink(new Uri(P(l, "url").GetString()!)) : new XLHyperlink($"'{P(l, "sheet").GetString()}'!{P(l, "cell").GetString()}"));
                    }
                    if (Has(cell, "comment")) x.CreateComment().AddText(P(cell, "comment").GetString()!);
                    c++;
                }
                r++;
            }
            if (Has(sh, "row_heights")) foreach (var p in P(sh, "row_heights").EnumerateObject()) ws.Row(int.Parse(p.Name)).Height = p.Value.GetDouble();
            if (Has(sh, "hidden_rows")) foreach (var h in P(sh, "hidden_rows").EnumerateArray()) ws.Row(h.GetInt32()).Hide();
            if (Has(sh, "outline_rows")) foreach (var g in P(sh, "outline_rows").EnumerateArray())
            {
                if (Has(g, "collapsed")) throw new No("collapsed outline rows");
                for (int i = P(g, "from").GetInt32(); i <= P(g, "to").GetInt32(); i++)
                {
                    ws.Row(i).OutlineLevel = Math.Max(ws.Row(i).OutlineLevel, P(g, "level").GetInt32());
                    if (Has(g, "hidden")) ws.Row(i).Hide();
                }
            }
            if (Has(sh, "merges")) foreach (var m in P(sh, "merges").EnumerateArray()) ws.Range(m.GetString()!).Merge();
            if (Has(sh, "autofilter")) ws.Range(P(sh, "autofilter").GetString()!).SetAutoFilter();
            if (Has(sh, "tables")) foreach (var t in P(sh, "tables").EnumerateArray())
            {
                var tb = ws.Range(P(t, "range").GetString()!).CreateTable(P(t, "name").GetString()!);
                tb.Theme = XLTableTheme.FromName(P(t, "style").GetString()!.Replace(" ", ""));
            }
            if (Has(sh, "validations")) foreach (var v in P(sh, "validations").EnumerateArray())
            {
                var dv = ws.Range(P(v, "range").GetString()!).CreateDataValidation();
                if (P(v, "type").GetString() == "list") dv.List("\"" + string.Join(",", P(v, "source").EnumerateArray().Select(s => s.GetString())) + "\"");
                else dv.WholeNumber.Between(P(v, "min").GetInt32(), P(v, "max").GetInt32());
                if (Has(v, "error")) { dv.ShowErrorMessage = true; dv.ErrorTitle = "Invalid"; dv.ErrorMessage = P(v, "error").GetString()!; }
            }
            if (Has(sh, "cond_formats")) foreach (var cf in P(sh, "cond_formats").EnumerateArray())
            {
                var rng = ws.Range(P(cf, "range").GetString()!);
                if (P(cf, "type").GetString() == "cell")
                {
                    var val = P(cf, "value");
                    var fmt = rng.AddConditionalFormat();
                    var op = P(cf, "op").GetString();
                                                            var when = op switch
                    {
                        "=" => val.ValueKind == JsonValueKind.String ? fmt.WhenEquals(val.GetString()!) : fmt.WhenEquals(val.GetDouble().ToString(System.Globalization.CultureInfo.InvariantCulture)),
                        ">" => fmt.WhenGreaterThan(val.GetDouble()),
                        "<" => fmt.WhenLessThan(val.GetDouble()),
                        ">=" => fmt.WhenEqualOrGreaterThan(val.GetDouble()),
                        "<=" => fmt.WhenEqualOrLessThan(val.GetDouble()),
                        _ => throw new No("conditional format operator " + op),
                    };
                    if (Has(cf, "font_color")) when.Font.SetFontColor(C(P(cf, "font_color").GetString()!));
                    if (Has(cf, "fill")) when.Fill.SetBackgroundColor(C(P(cf, "fill").GetString()!));
                }
                else if (P(cf, "type").GetString() == "color_scale")
                {
                    var cs = P(cf, "colors");
                    rng.AddConditionalFormat().ColorScale().LowestValue(C(cs[0].GetString()!)).Midpoint(XLCFContentType.Percentile, 50, C(cs[1].GetString()!)).HighestValue(C(cs[2].GetString()!));
                }
                else throw new No("conditional format " + P(cf, "type").GetString());
            }
            if (Has(sh, "print"))
            {
                var p = P(sh, "print");
                if (Has(p, "header") || Has(p, "footer")) throw new No("header/footer codes (ClosedXML has no raw header/footer string API)");
                ws.PageSetup.PageOrientation = Has(p, "orientation") && P(p, "orientation").GetString() == "landscape" ? XLPageOrientation.Landscape : XLPageOrientation.Portrait;
                if (Has(p, "paper")) ws.PageSetup.PaperSize = (XLPaperSize)P(p, "paper").GetInt32();
                if (Has(p, "fit_width")) { ws.PageSetup.PagesWide = 1; ws.PageSetup.PagesTall = 0; }
                if (Has(p, "repeat_rows")) ws.PageSetup.SetRowsToRepeatAtTop(P(p, "repeat_rows")[0].GetInt32(), P(p, "repeat_rows")[1].GetInt32());
                if (Has(p, "margins")) { var m = P(p, "margins"); ws.PageSetup.Margins.Left = P(m, "left").GetDouble(); ws.PageSetup.Margins.Right = P(m, "right").GetDouble(); ws.PageSetup.Margins.Top = P(m, "top").GetDouble(); ws.PageSetup.Margins.Bottom = P(m, "bottom").GetDouble(); }
                if (Has(p, "area")) ws.PageSetup.PrintAreas.Add(P(p, "area").GetString()!);
                if (Has(p, "h_breaks")) foreach (var b in P(p, "h_breaks").EnumerateArray()) ws.PageSetup.AddHorizontalPageBreak(b.GetInt32());
                if (Has(p, "v_breaks")) foreach (var b in P(p, "v_breaks").EnumerateArray()) ws.PageSetup.AddVerticalPageBreak(b.GetInt32());
            }
        }
        if (Has(kase, "names")) foreach (var n in P(kase, "names").EnumerateArray()) wb.DefinedNames.Add(P(n, "name").GetString()!, P(n, "ref").GetString()!.TrimStart('='));
        wb.SaveAs(outPath);
    }
}
