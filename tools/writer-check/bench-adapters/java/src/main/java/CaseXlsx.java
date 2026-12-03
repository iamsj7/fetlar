import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import java.io.*;
import java.time.*;
import java.util.*;
import org.apache.poi.common.usermodel.HyperlinkType;
import org.apache.poi.ss.usermodel.*;
import org.apache.poi.ss.util.*;
import org.apache.poi.xssf.usermodel.*;

/** java CaseXlsx <case.json> <out.xlsx>: writes an xlsx case with Apache POI XSSF (public API). Exit 3: unsupported. */
public class CaseXlsx {
    static class No extends RuntimeException { No(String m) { super(m); } }
    static XSSFColor rgb(String s) { return new XSSFColor(new byte[]{(byte) 0xFF, (byte) Integer.parseInt(s.substring(0, 2), 16), (byte) Integer.parseInt(s.substring(2, 4), 16), (byte) Integer.parseInt(s.substring(4, 6), 16)}, null); }
    static BorderStyle border(String s) {
        return switch (s) { case "thin" -> BorderStyle.THIN; case "medium" -> BorderStyle.MEDIUM; case "dashed" -> BorderStyle.DASHED;
            case "dotted" -> BorderStyle.DOTTED; case "thick" -> BorderStyle.THICK; case "double" -> BorderStyle.DOUBLE; default -> BorderStyle.HAIR; };
    }
    static final Map<String, CellStyle> cache = new HashMap<>();

    static CellStyle style(XSSFWorkbook wb, JsonNode cell, String text) {
        String key = cell.path("style").toString() + cell.path("fmt") + cell.path("bold") + text.contains("\n");
        CellStyle hit = cache.get(key);
        if (hit != null) return hit;
        JsonNode st = cell.path("style");
        XSSFCellStyle cs = wb.createCellStyle();
        JsonNode f = st.path("font");
        if (f.size() > 0 || cell.path("bold").asBoolean()) {
            XSSFFont font = wb.createFont();
            font.setBold(f.path("bold").asBoolean() || cell.path("bold").asBoolean());
            font.setItalic(f.path("italic").asBoolean());
            if (f.has("underline")) font.setUnderline(f.get("underline").asText().equals("double") ? Font.U_DOUBLE : Font.U_SINGLE);
            font.setStrikeout(f.path("strike").asBoolean());
            if (f.has("size")) font.setFontHeightInPoints((short) f.get("size").asInt());
            if (f.has("name")) font.setFontName(f.get("name").asText());
            if (f.has("color")) font.setColor(rgb(f.get("color").asText()));
            cs.setFont(font);
        }
        if (st.has("fill")) { cs.setFillForegroundColor(rgb(st.get("fill").asText())); cs.setFillPattern(FillPatternType.SOLID_FOREGROUND); }
        JsonNode b = st.path("border");
        for (String side : new String[]{"left", "right", "top", "bottom"}) {
            JsonNode x = b.has(side) ? b.get(side) : b.path("all");
            if (!x.has("style")) continue;
            BorderStyle bs = border(x.get("style").asText());
            switch (side) { case "left" -> cs.setBorderLeft(bs); case "right" -> cs.setBorderRight(bs); case "top" -> cs.setBorderTop(bs); default -> cs.setBorderBottom(bs); }
            if (x.has("color")) { XSSFColor c = rgb(x.get("color").asText());
                switch (side) { case "left" -> cs.setLeftBorderColor(c); case "right" -> cs.setRightBorderColor(c); case "top" -> cs.setTopBorderColor(c); default -> cs.setBottomBorderColor(c); } }
        }
        JsonNode al = st.path("align");
        if (al.has("h")) cs.setAlignment(switch (al.get("h").asText()) { case "left" -> HorizontalAlignment.LEFT; case "right" -> HorizontalAlignment.RIGHT;
            case "center_across" -> HorizontalAlignment.CENTER_SELECTION; default -> HorizontalAlignment.CENTER; });
        if (al.has("v")) cs.setVerticalAlignment(switch (al.get("v").asText()) { case "top" -> VerticalAlignment.TOP; case "bottom" -> VerticalAlignment.BOTTOM; default -> VerticalAlignment.CENTER; });
        if (al.path("wrap").asBoolean() || text.contains("\n")) cs.setWrapText(true);
        if (al.has("indent")) cs.setIndention((short) al.get("indent").asInt());
        if (al.has("rotation")) cs.setRotation(al.get("rotation").isTextual() ? (short) 255 : (short) al.get("rotation").asInt());
        if (al.path("shrink").asBoolean()) cs.setShrinkToFit(true);
        if (al.path("rtl").asBoolean()) throw new No("cell reading order (no POI API)");
        if (cell.has("fmt")) cs.setDataFormat(wb.createDataFormat().getFormat(cell.get("fmt").asText()));
        cache.put(key, cs);
        return cs;
    }

    public static void main(String[] a) throws Exception {
        JsonNode kase = new ObjectMapper().readTree(new File(a[0]));
        try { run(kase, a[1]); } catch (No e) { System.err.println(e.getMessage()); System.exit(3); }
    }

    static void run(JsonNode kase, String out) throws Exception {
        XSSFWorkbook wb = new XSSFWorkbook();
        CreationHelper ch = wb.getCreationHelper();
        for (JsonNode sh : kase.get("sheets")) {
            XSSFSheet ws = wb.createSheet(sh.get("name").asText());
            if (sh.path("rtl").asBoolean()) ws.setRightToLeft(true);
            if (sh.has("freeze")) ws.createFreezePane(sh.get("freeze").get(1).asInt(), sh.get("freeze").get(0).asInt());
            int ci = 0;
            for (JsonNode c : sh.path("cols")) { if (c.has("width")) ws.setColumnWidth(ci, (int) (c.get("width").asDouble() * 256)); ci++; }
            for (JsonNode c : sh.path("hidden_cols")) ws.setColumnHidden(c.asInt(), true);
            XSSFDrawing drawing = null;
            int r = 0;
            for (JsonNode row : sh.get("rows")) {
                XSSFRow xr = ws.createRow(r);
                int c = 0;
                for (JsonNode cell : row) {
                    XSSFCell x = xr.createCell(c);
                    JsonNode v = cell.path("v");
                    String t = cell.path("t").asText("");
                    String text = v.isTextual() ? v.asText() : "";
                    if (t.equals("error") && !cell.has("f")) throw new No("error values");
                    if (cell.has("f")) x.setCellFormula(cell.get("f").asText());
                    else if (t.equals("date")) {
                        String s = v.asText();
                        x.setCellValue(s.contains("T") ? LocalDateTime.parse(s) : LocalDate.parse(s).atStartOfDay());
                    } else if (v.isBoolean()) x.setCellValue(v.asBoolean());
                    else if (v.isNumber()) x.setCellValue(v.asDouble());
                    else if (v.isTextual()) x.setCellValue(text);
                    CellStyle cs = style(wb, cell, text);
                    boolean styled = cell.has("style") || cell.has("fmt") || cell.has("bold") || text.contains("\n");
                    if (styled || t.equals("date")) {
                        if (t.equals("date") && !cell.has("fmt")) { XSSFCellStyle d = wb.createCellStyle(); d.cloneStyleFrom(cs); d.setDataFormat((short) 14); cs = d; }
                        x.setCellStyle(cs);
                    }
                    if (cell.has("link")) {
                        JsonNode l = cell.get("link");
                        Hyperlink h = ch.createHyperlink(l.has("url") ? HyperlinkType.URL : HyperlinkType.DOCUMENT);
                        h.setAddress(l.has("url") ? l.get("url").asText() : "'" + l.get("sheet").asText() + "'!" + l.get("cell").asText());
                        x.setHyperlink(h);
                    }
                    if (cell.has("comment")) {
                        if (drawing == null) drawing = ws.createDrawingPatriarch();
                        ClientAnchor an = ch.createClientAnchor();
                        an.setCol1(c + 1); an.setCol2(c + 3); an.setRow1(r); an.setRow2(r + 3);
                        Comment cm = drawing.createCellComment(an);
                        cm.setString(ch.createRichTextString(cell.get("comment").asText()));
                        x.setCellComment(cm);
                    }
                    c++;
                }
                r++;
            }
            for (Iterator<Map.Entry<String, JsonNode>> it = sh.path("row_heights").fields(); it.hasNext(); ) {
                var e = it.next(); ws.getRow(Integer.parseInt(e.getKey()) - 1).setHeightInPoints((float) e.getValue().asDouble());
            }
            for (JsonNode h : sh.path("hidden_rows")) ws.getRow(h.asInt() - 1).setZeroHeight(true);
            for (JsonNode g : sh.path("outline_rows")) {
                if (g.path("collapsed").asBoolean()) throw new No("collapsed outline rows");
                ws.groupRow(g.get("from").asInt() - 1, g.get("to").asInt() - 1);
                if (g.path("hidden").asBoolean()) for (int i = g.get("from").asInt(); i <= g.get("to").asInt(); i++) ws.getRow(i - 1).setZeroHeight(true);
            }
            for (JsonNode m : sh.path("merges")) ws.addMergedRegion(CellRangeAddress.valueOf(m.asText()));
            if (sh.has("autofilter")) ws.setAutoFilter(CellRangeAddress.valueOf(sh.get("autofilter").asText()));
            for (JsonNode t : sh.path("tables")) {
                XSSFTable tb = ws.createTable(new AreaReference(t.get("range").asText(), wb.getSpreadsheetVersion()));
                tb.setName(t.get("name").asText());
                tb.setDisplayName(t.get("name").asText());
                tb.getCTTable().addNewTableStyleInfo().setName(t.get("style").asText().replace(" ", ""));
                tb.getCTTable().getTableStyleInfo().setShowRowStripes(true);
                tb.getCTTable().getAutoFilter();
            }
            DataValidationHelper dvh = ws.getDataValidationHelper();
            for (JsonNode v : sh.path("validations")) {
                CellRangeAddressList range = new CellRangeAddressList();
                range.addCellRangeAddress(CellRangeAddress.valueOf(v.get("range").asText()));
                DataValidation dv;
                if (v.get("type").asText().equals("list")) {
                    List<String> items = new ArrayList<>(); v.get("source").forEach(s -> items.add(s.asText()));
                    dv = dvh.createValidation(dvh.createExplicitListConstraint(items.toArray(new String[0])), range);
                } else {
                    dv = dvh.createValidation(dvh.createIntegerConstraint(DataValidationConstraint.OperatorType.BETWEEN, v.get("min").asText(), v.get("max").asText()), range);
                }
                if (v.has("error")) { dv.setShowErrorBox(true); dv.createErrorBox("Invalid", v.get("error").asText()); }
                ws.addValidationData(dv);
            }
            SheetConditionalFormatting scf = ws.getSheetConditionalFormatting();
            for (JsonNode cf : sh.path("cond_formats")) {
                CellRangeAddress[] rng = {CellRangeAddress.valueOf(cf.get("range").asText())};
                if (cf.get("type").asText().equals("cell")) {
                    byte op = switch (cf.get("op").asText()) { case "=" -> ComparisonOperator.EQUAL; case ">" -> ComparisonOperator.GT; case "<" -> ComparisonOperator.LT;
                        case ">=" -> ComparisonOperator.GE; case "<=" -> ComparisonOperator.LE; default -> ComparisonOperator.NOT_EQUAL; };
                    JsonNode val = cf.get("value");
                    String formula = val.isTextual() ? "\"" + val.asText().replace("\"", "\"\"") + "\"" : val.asText();
                    ConditionalFormattingRule rule = scf.createConditionalFormattingRule(op, formula);
                    if (cf.has("font_color")) rule.createFontFormatting().setFontColor(rgb(cf.get("font_color").asText()));
                    if (cf.has("fill")) { PatternFormatting pf = rule.createPatternFormatting(); pf.setFillBackgroundColor(rgb(cf.get("fill").asText())); pf.setFillPattern(PatternFormatting.SOLID_FOREGROUND); }
                    scf.addConditionalFormatting(rng, rule);
                } else if (cf.get("type").asText().equals("color_scale")) {
                    ConditionalFormattingRule rule = scf.createConditionalFormattingColorScaleRule();
                    ColorScaleFormatting cs = rule.getColorScaleFormatting();
                    cs.setNumControlPoints(3);
                    Color[] cols = new Color[3];
                    for (int i = 0; i < 3; i++) cols[i] = rgb(cf.get("colors").get(i).asText());
                    cs.setColors(cols);
                    cs.getThresholds()[0].setRangeType(ConditionalFormattingThreshold.RangeType.MIN);
                    cs.getThresholds()[1].setRangeType(ConditionalFormattingThreshold.RangeType.PERCENTILE); cs.getThresholds()[1].setValue(50d);
                    cs.getThresholds()[2].setRangeType(ConditionalFormattingThreshold.RangeType.MAX);
                    scf.addConditionalFormatting(rng, rule);
                } else throw new No("conditional format " + cf.get("type").asText());
            }
            JsonNode p = sh.path("print");
            if (!p.isMissingNode()) {
                if (p.has("header") || p.has("footer")) throw new No("header/footer codes (POI has no raw header/footer string API)");
                PrintSetup ps = ws.getPrintSetup();
                ps.setLandscape(p.path("orientation").asText().equals("landscape"));
                if (p.has("paper")) ps.setPaperSize((short) p.get("paper").asInt());
                if (p.path("fit_width").asBoolean()) { ws.setFitToPage(true); ps.setFitWidth((short) 1); ps.setFitHeight((short) 0); }
                if (p.has("repeat_rows")) ws.setRepeatingRows(new CellRangeAddress(p.get("repeat_rows").get(0).asInt() - 1, p.get("repeat_rows").get(1).asInt() - 1, -1, -1));
                if (p.has("margins")) { JsonNode m = p.get("margins");
                    ws.setMargin(Sheet.LeftMargin, m.get("left").asDouble()); ws.setMargin(Sheet.RightMargin, m.get("right").asDouble());
                    ws.setMargin(Sheet.TopMargin, m.get("top").asDouble()); ws.setMargin(Sheet.BottomMargin, m.get("bottom").asDouble()); }
                if (p.has("area")) wb.setPrintArea(wb.getSheetIndex(ws), p.get("area").asText());
                for (JsonNode b : p.path("h_breaks")) ws.setRowBreak(b.asInt() - 1);
                for (JsonNode b : p.path("v_breaks")) ws.setColumnBreak(b.asInt() - 1);
            }
        }
        for (JsonNode n : kase.path("names")) {
            Name nm = wb.createName();
            nm.setNameName(n.get("name").asText());
            nm.setRefersToFormula(n.get("ref").asText().replaceFirst("^=", ""));
        }
        wb.getCreationHelper().createFormulaEvaluator().evaluateAll();
        try (OutputStream o = new BufferedOutputStream(new FileOutputStream(out))) { wb.write(o); }
        wb.close();
    }
}
