// node case-xlsx-exceljs.mjs <case.json> <out.xlsx>: writes an xlsx case with ExcelJS (public API only).
// Exit 3 when the case needs something this mapping or the library lacks.
import fs from "node:fs";
import { createRequire } from "node:module";
const ExcelJS = createRequire(import.meta.url)("exceljs");

const [casePath, out] = process.argv.slice(2);
const kase = JSON.parse(fs.readFileSync(casePath, "utf8"));
class Unsupported extends Error {}
const argb = (rgb) => "FF" + rgb.toUpperCase();
const parseDate = (s) => new Date(/T/.test(s) ? s + "Z" : s + "T00:00:00Z");
const colLetters = (n) => { let s = ""; n += 1; while (n) { const r = (n - 1) % 26; s = String.fromCharCode(65 + r) + s; n = Math.floor((n - 1) / 26); } return s; };
const a1 = (ref) => { const m = /^([A-Z]+)(\d+)$/.exec(ref); let c = 0; for (const ch of m[1]) c = c * 26 + ch.charCodeAt(0) - 64; return [Number(m[2]), c]; };
const OPS = { "=": "equal", ">": "greaterThan", "<": "lessThan", ">=": "greaterThanOrEqual", "<=": "lessThanOrEqual", "<>": "notEqual", "!=": "notEqual" };

function style(cell, text) {
  const st = JSON.parse(JSON.stringify(cell.style || {}));
  if (cell.bold) (st.font ||= {}).bold = true;
  const o = {};
  const f = st.font || {};
  if (Object.keys(f).length) {
    o.font = {};
    if (f.bold) o.font.bold = true;
    if (f.italic) o.font.italic = true;
    if (f.underline) o.font.underline = f.underline === "double" ? "double" : true;
    if (f.strike) o.font.strike = true;
    if (f.size) o.font.size = f.size;
    if (f.name) o.font.name = f.name;
    if (f.color) o.font.color = { argb: argb(f.color) };
  }
  if (st.fill) o.fill = { type: "pattern", pattern: "solid", fgColor: { argb: argb(st.fill) } };
  if (st.border) {
    o.border = {};
    for (const side of ["left", "right", "top", "bottom"]) {
      const b = st.border[side] || st.border.all;
      if (b) o.border[side] = { style: b.style, ...(b.color ? { color: { argb: argb(b.color) } } : {}) };
    }
  }
  const al = st.align;
  if (al || /\n/.test(text || "")) {
    o.alignment = {};
    if (al?.h) o.alignment.horizontal = al.h === "center_across" ? "centerContinuous" : al.h;
    if (al?.v) o.alignment.vertical = al.v === "middle" ? "middle" : al.v;
    if (al?.wrap || /\n/.test(text || "")) o.alignment.wrapText = true;
    if (al?.indent) o.alignment.indent = al.indent;
    if (al?.rotation !== undefined) o.alignment.textRotation = al.rotation === "stacked" ? 255 : al.rotation;
    if (al?.shrink) o.alignment.shrinkToFit = true;
    if (al?.rtl) o.alignment.readingOrder = "rtl";
  }
  return { o, fmt: cell.fmt };
}

process.on("uncaughtException", (e) => { console.error(e instanceof Unsupported ? e.message : e); process.exit(e instanceof Unsupported ? 3 : 1); });
const wb = new ExcelJS.Workbook();
for (const sh of kase.sheets) {
  const ws = wb.addWorksheet(sh.name, { views: [{ rightToLeft: !!sh.rtl }] });
  if (sh.freeze) Object.assign(ws.views[0], { state: "frozen", ySplit: sh.freeze[0], xSplit: sh.freeze[1] });
  (sh.cols || []).forEach((c, i) => { if (c.width) ws.getColumn(i + 1).width = c.width; });
  (sh.hidden_cols || []).forEach((i) => { ws.getColumn(i + 1).hidden = true; });
  sh.rows.forEach((row, r) => row.forEach((cell, c) => {
    const x = ws.getCell(r + 1, c + 1);
    let v = cell.v;
    if (cell.t === "date") v = parseDate(v);
    if (cell.f !== undefined) x.value = { formula: cell.f, result: cell.t === "error" ? { error: v } : v ?? undefined };
    else if (cell.t === "error") x.value = { error: v };
    else if (cell.link) x.value = cell.link.url ? { text: v, hyperlink: cell.link.url }
      : { text: v, hyperlink: `#'${cell.link.sheet}'!${cell.link.cell}` };
    else if (v !== null && v !== undefined) x.value = v;
    const { o, fmt } = style(cell, typeof v === "string" ? v : "");
    Object.assign(x, o);
    if (fmt) x.numFmt = fmt;
    if (cell.comment) x.note = cell.comment;
  }));
  for (const [r, h] of Object.entries(sh.row_heights || {})) ws.getRow(Number(r)).height = h;
  for (const r of sh.hidden_rows || []) ws.getRow(r).hidden = true;
  for (const g of sh.outline_rows || []) for (let r = g.from; r <= g.to; r++) {
    const row = ws.getRow(r);
    row.outlineLevel = Math.max(row.outlineLevel || 0, g.level);
    if (g.hidden) row.hidden = true;
  }
  if (sh.outline_rows?.some((g) => g.collapsed)) throw new Unsupported("collapsed outline rows");
  for (const m of sh.merges || []) ws.mergeCells(m);
  if (sh.autofilter) { const [a, b] = sh.autofilter.split(":"); ws.autoFilter = { from: a, to: b }; }
  for (const t of sh.tables || []) {
    const [tl, br] = t.range.split(":");
    const [r1, c1] = a1(tl), [r2, c2] = a1(br);
    const rows = [];
    for (let r = r1 + 1; r <= r2; r++) rows.push(Array.from({ length: c2 - c1 + 1 }, (_, i) => ws.getCell(r, c1 + i).value));
    ws.addTable({ name: t.name, ref: tl, headerRow: true, style: { theme: t.style.replace(/ /g, ""), showRowStripes: true },
                  columns: t.columns.map((n) => ({ name: n })), rows });
  }
  for (const v of sh.validations || []) {
    const [tl, br] = v.range.includes(":") ? v.range.split(":") : [v.range, v.range];
    const [r1, c1] = a1(tl), [r2, c2] = a1(br);
    for (let r = r1; r <= r2; r++) for (let c = c1; c <= c2; c++) {
      ws.getCell(r, c).dataValidation = v.type === "list"
        ? { type: "list", allowBlank: true, formulae: [`"${v.source.join(",")}"`] }
        : { type: "whole", operator: "between", allowBlank: true, formulae: [v.min, v.max],
            ...(v.error ? { showErrorMessage: true, errorTitle: "Invalid", error: v.error } : {}) };
    }
  }
  for (const cf of sh.cond_formats || []) {
    if (cf.type === "cell") {
      const val = typeof cf.value === "string" ? `"${cf.value.replace(/"/g, '""')}"` : cf.value;
      ws.addConditionalFormatting({ ref: cf.range, rules: [{ type: "cellIs", operator: OPS[cf.op], formulae: [val],
        style: { ...(cf.font_color ? { font: { color: { argb: argb(cf.font_color) } } } : {}),
                 ...(cf.fill ? { fill: { type: "pattern", pattern: "solid", bgColor: { argb: argb(cf.fill) } } } : {}) } }] });
    } else if (cf.type === "color_scale") {
      ws.addConditionalFormatting({ ref: cf.range, rules: [{ type: "colorScale",
        cfvo: [{ type: "min" }, { type: "percentile", value: 50 }, { type: "max" }], color: cf.colors.map((c) => ({ argb: argb(c) })) }] });
    } else throw new Unsupported(`conditional format ${cf.type}`);
  }
  const p = sh.print;
  if (p) {
    ws.pageSetup = { orientation: p.orientation, paperSize: p.paper,
      ...(p.fit_width ? { fitToPage: true, fitToWidth: 1, fitToHeight: 0 } : {}),
      ...(p.margins ? { margins: { ...p.margins, header: 0.3, footer: 0.3 } } : {}),
      ...(p.area ? { printArea: p.area } : {}),
      ...(p.repeat_rows ? { printTitlesRow: `${p.repeat_rows[0]}:${p.repeat_rows[1]}` } : {}) };
    if (p.header || p.footer) ws.headerFooter = { oddHeader: p.header, oddFooter: p.footer };
    for (const b of p.h_breaks || []) ws.getRow(b).addPageBreak();
    for (const b of p.v_breaks || []) {
      if (typeof ws.getColumn(b).addPageBreak !== "function") throw new Unsupported("vertical page breaks");
      ws.getColumn(b).addPageBreak();
    }
  }
}
for (const n of kase.names || []) wb.definedNames.add(n.ref.replace(/^=/, ""), n.name);

await wb.xlsx.writeFile(out);
