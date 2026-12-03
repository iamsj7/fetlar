import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import java.io.*;
import java.util.*;
import org.apache.poi.xwpf.usermodel.*;

/** java CaseDocx <case.json> <out.docx>: writes a docx case with Apache POI XWPF. Maps headings, paragraphs, runs,
 *  simple tables, page breaks and properties; everything else exits 3 (lists need hand-built numbering XML). */
public class CaseDocx {
    static class No extends RuntimeException { No(String m) { super(m); } }

    public static void main(String[] a) throws Exception {
        JsonNode kase = new ObjectMapper().readTree(new File(a[0]));
        try { run(kase, a[1]); } catch (No e) { System.err.println(e.getMessage()); System.exit(3); }
    }

    static void run(JsonNode kase, String out) throws Exception {
        Set<String> top = Set.of("kind", "about", "blocks", "properties", "asserts", "informational", "features");
        for (Iterator<String> it = kase.fieldNames(); it.hasNext(); ) { String k = it.next(); if (!top.contains(k)) throw new No("case key " + k); }
        try (XWPFDocument d = new XWPFDocument()) {
            for (JsonNode b : kase.get("blocks")) {
                switch (b.get("type").asText()) {
                    case "heading" -> {
                        if (b.has("rtl") || b.has("style") || b.has("runs")) throw new No("heading options");
                        XWPFParagraph p = d.createParagraph();
                        p.setStyle("Heading" + b.get("level").asInt());
                        p.createRun().setText(b.get("text").asText());
                    }
                    case "paragraph" -> {
                        Set<String> ok = Set.of("type", "text", "runs", "align", "indent_left", "indent_first", "indent_hanging", "space_before", "space_after", "keep_with_next", "page_break_before", "rtl", "read_as", "about");
                        for (Iterator<String> it = b.fieldNames(); it.hasNext(); ) { String k = it.next(); if (!ok.contains(k)) throw new No("paragraph key " + k); }
                        XWPFParagraph p = d.createParagraph();
                        if (b.has("align")) p.setAlignment(switch (b.get("align").asText()) { case "right" -> ParagraphAlignment.RIGHT; case "center" -> ParagraphAlignment.CENTER;
                            case "justify" -> ParagraphAlignment.BOTH; default -> ParagraphAlignment.LEFT; });
                        if (b.has("indent_left")) p.setIndentationLeft((int) (b.get("indent_left").asDouble() * 1440));
                        if (b.has("indent_first")) p.setIndentationFirstLine((int) (b.get("indent_first").asDouble() * 1440));
                        if (b.has("indent_hanging")) p.setIndentationHanging((int) (b.get("indent_hanging").asDouble() * 1440));
                        if (b.has("space_before")) p.setSpacingBefore(b.get("space_before").asInt() * 20);
                        if (b.has("space_after")) p.setSpacingAfter(b.get("space_after").asInt() * 20);
                        if (b.path("keep_with_next").asBoolean()) throw new No("keep_with_next (not in the XWPF API)");
                        if (b.path("page_break_before").asBoolean()) p.setPageBreak(true);
                        if (b.path("rtl").asBoolean()) p.getCTP().addNewPPr().addNewBidi();
                        JsonNode runs = b.has("runs") ? b.get("runs") : new ObjectMapper().createArrayNode().addObject().put("text", b.path("text").asText());
                        for (JsonNode r : runs) {
                            Set<String> rk = Set.of("text", "bold", "italic", "underline", "strike", "color", "size", "font");
                            for (Iterator<String> it = r.fieldNames(); it.hasNext(); ) { String k = it.next(); if (!rk.contains(k)) throw new No("run key " + k); }
                            XWPFRun x = p.createRun();
                            x.setText(r.get("text").asText());
                            x.setBold(r.path("bold").asBoolean()); x.setItalic(r.path("italic").asBoolean()); x.setStrike(r.path("strike").asBoolean());
                            if (r.has("underline")) x.setUnderline(r.get("underline").asText().equals("double") ? UnderlinePatterns.DOUBLE : UnderlinePatterns.SINGLE);
                            if (r.has("color")) x.setColor(r.get("color").asText());
                            if (r.has("size")) x.setFontSize(r.get("size").asInt());
                            if (r.has("font")) x.setFontFamily(r.get("font").asText());
                        }
                    }
                    case "table" -> {
                        Set<String> ok = Set.of("type", "rows", "header_rows", "read_as", "about");
                        for (Iterator<String> it = b.fieldNames(); it.hasNext(); ) { String k = it.next(); if (!ok.contains(k)) throw new No("table key " + k); }
                        JsonNode rows = b.get("rows");
                        XWPFTable t = d.createTable(rows.size(), rows.get(0).size());
                        for (int i = 0; i < rows.size(); i++) {
                            if (i < b.path("header_rows").asInt()) t.getRow(i).setRepeatHeader(true);
                            for (int j = 0; j < rows.get(i).size(); j++) {
                                XWPFParagraph cp = t.getRow(i).getCell(j).getParagraphs().get(0);
                                XWPFRun r = cp.createRun(); r.setText(rows.get(i).get(j).asText()); r.setBold(i < b.path("header_rows").asInt());
                            }
                        }
                    }
                    case "page_break" -> d.createParagraph().createRun().addBreak(BreakType.PAGE);
                    default -> throw new No("block type " + b.get("type").asText());
                }
            }
            JsonNode p = kase.path("properties");
            for (Iterator<String> it = p.fieldNames(); it.hasNext(); ) { String k = it.next(); if (!Set.of("title", "author", "subject", "keywords").contains(k)) throw new No("property " + k); }
            var core = d.getProperties().getCoreProperties();
            if (p.has("title")) core.setTitle(p.get("title").asText());
            if (p.has("author")) core.setCreator(p.get("author").asText());
            if (p.has("subject")) core.setSubjectProperty(p.get("subject").asText());
            if (p.has("keywords")) core.setKeywords(p.get("keywords").asText());
            try (OutputStream o = new BufferedOutputStream(new FileOutputStream(out))) { d.write(o); }
        }
    }
}
