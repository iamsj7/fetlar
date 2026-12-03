// node case-docx.mjs <case.json> <out.docx>: writes a docx case with the `docx` npm package (public API only).
// Maps headings, paragraphs (alignment, indents, spacing, rtl, run formatting), lists, simple tables, page breaks and
// core properties. Anything else exits 3.
import fs from "node:fs";
import { createRequire } from "node:module";
const d = createRequire(import.meta.url)("docx");

const [casePath, out] = process.argv.slice(2);
const kase = JSON.parse(fs.readFileSync(casePath, "utf8"));
const no = (m) => { console.error(m); process.exit(3); };
const tw = (inches) => Math.round(inches * 1440);
const ALIGN = { left: d.AlignmentType.LEFT, right: d.AlignmentType.RIGHT, center: d.AlignmentType.CENTER, justify: d.AlignmentType.JUSTIFIED };
const HEADINGS = [null, d.HeadingLevel.HEADING_1, d.HeadingLevel.HEADING_2, d.HeadingLevel.HEADING_3, d.HeadingLevel.HEADING_4, d.HeadingLevel.HEADING_5, d.HeadingLevel.HEADING_6];

for (const k of Object.keys(kase)) if (!["kind", "about", "blocks", "properties", "name", "asserts", "informational", "features"].includes(k)) no(`case key ${k}`);

function run(r) {
  for (const k of Object.keys(r)) if (!["text", "bold", "italic", "underline", "strike", "color", "size", "font", "rtl", "highlight", "small_caps", "subscript", "superscript"].includes(k)) no(`run key ${k}`);
  return new d.TextRun({
    text: r.text, bold: r.bold, italics: r.italic, strike: r.strike, color: r.color, size: r.size ? r.size * 2 : undefined,
    font: r.font, rightToLeft: r.rtl, highlight: r.highlight, smallCaps: r.small_caps, subScript: r.subscript, superScript: r.superscript,
    underline: r.underline ? { type: r.underline === "double" ? d.UnderlineType.DOUBLE : d.UnderlineType.SINGLE } : undefined,
  });
}

const ordered = { reference: "ordered", levels: Array.from({ length: 9 }, (_, i) => ({ level: i, format: d.LevelFormat.DECIMAL, text: `%${i + 1}.`, alignment: d.AlignmentType.START,
  style: { paragraph: { indent: { left: 720 * (i + 1), hanging: 360 } } } })) };

const children = [];
for (const b of kase.blocks) {
  if (b.read_as !== undefined && b.type !== "table") { /* expectation only */ }
  if (b.type === "heading") {
    if (b.rtl || b.style || b.runs) no("heading options");
    children.push(new d.Paragraph({ heading: HEADINGS[b.level], children: [new d.TextRun(b.text)] }));
  } else if (b.type === "paragraph") {
    for (const k of Object.keys(b)) if (!["type", "text", "runs", "align", "indent_left", "indent_first", "indent_hanging", "space_before", "space_after", "line_spacing", "keep_with_next", "page_break_before", "rtl", "read_as", "about"].includes(k)) no(`paragraph key ${k}`);
    children.push(new d.Paragraph({
      children: (b.runs || [{ text: b.text }]).map(run),
      alignment: b.align ? ALIGN[b.align] : undefined, bidirectional: b.rtl,
      indent: (b.indent_left !== undefined || b.indent_first !== undefined || b.indent_hanging !== undefined)
        ? { left: tw(b.indent_left || 0), firstLine: b.indent_first ? tw(b.indent_first) : undefined, hanging: b.indent_hanging ? tw(b.indent_hanging) : undefined } : undefined,
      spacing: (b.space_before !== undefined || b.space_after !== undefined || b.line_spacing !== undefined)
        ? { before: (b.space_before || 0) * 20, after: (b.space_after || 0) * 20, ...(b.line_spacing ? { line: Math.round(240 * b.line_spacing), lineRule: d.LineRuleType.AUTO } : {}) } : undefined,
      keepNext: b.keep_with_next, pageBreakBefore: b.page_break_before,
    }));
  } else if (b.type === "list_item") {
    if (b.num_format || b.list || b.rtl || b.runs) no("list options");
    children.push(new d.Paragraph(b.ordered ? { text: b.text, numbering: { reference: "ordered", level: b.level } } : { text: b.text, bullet: { level: b.level } }));
  } else if (b.type === "table") {
    for (const k of Object.keys(b)) if (!["type", "rows", "header_rows", "rtl", "read_as", "about"].includes(k)) no(`table key ${k}`);
    children.push(new d.Table({ visuallyRightToLeft: b.rtl, rows: b.rows.map((row, i) => new d.TableRow({
      tableHeader: i < (b.header_rows || 0),
      children: row.map((t) => new d.TableCell({ children: [new d.Paragraph({ children: [new d.TextRun({ text: t, bold: i < (b.header_rows || 0) })] })] })) })) }));
  } else if (b.type === "page_break") {
    children.push(new d.Paragraph({ children: [new d.PageBreak()] }));
  } else no(`block type ${b.type}`);
}
const p = kase.properties || {};
for (const k of Object.keys(p)) if (!["title", "author", "subject", "keywords"].includes(k)) no(`property ${k}`);
const doc = new d.Document({ title: p.title, creator: p.author, subject: p.subject, keywords: p.keywords,
  numbering: { config: [ordered] }, sections: [{ children }] });
fs.writeFileSync(out, await d.Packer.toBuffer(doc));
