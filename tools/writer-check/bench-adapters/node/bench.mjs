// node bench.mjs <writer> <rows> <out>: the benchmark workloads with Node libraries.
// writers: exceljs-stream, exceljs, sheetjs, docx, csv-stringify
import fs from "node:fs";
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);

const [writer, rowsArg, out] = process.argv.slice(2);
const rows = Number(rowsArg);
const name = (i) => `Customer ${i}`;
const arabic = (i) => `العميل رقم ${i} في الرياض`;
const amount = (i) => (i % 10000) * 1.25;
const date = (i) => new Date(Date.UTC(2026, i % 12, (i % 28) + 1));
const HEAD = ["id", "name", "الاسم", "amount", "date", "paid"];

async function exceljs(stream) {
  const ExcelJS = require("exceljs");
  const wb = stream ? new ExcelJS.stream.xlsx.WorkbookWriter({ filename: out, useStyles: true, useSharedStrings: false })
                    : new ExcelJS.Workbook();
  const ws = wb.addWorksheet("Sheet1", { views: [{ rightToLeft: true }] });
  ws.addRow(HEAD).commit?.();
  for (let i = 0; i < rows; i++) {
    const r = ws.addRow([i, name(i), arabic(i), amount(i), date(i), i % 2 === 0]);
    r.getCell(4).numFmt = "#,##0.00";
    r.getCell(5).numFmt = "dd/mm/yyyy";
    if (stream) r.commit();
  }
  if (stream) { await ws.commit(); await wb.commit(); } else await wb.xlsx.writeFile(out);
}

function sheetjs() {
  const XLSX = require("xlsx");
  const ws = {};
  const put = (r, c, cell) => { ws[XLSX.utils.encode_cell({ r, c })] = cell; };
  HEAD.forEach((h, c) => put(0, c, { t: "s", v: h }));
  for (let i = 0; i < rows; i++) {
    const r = i + 1;
    put(r, 0, { t: "n", v: i });
    put(r, 1, { t: "s", v: name(i) });
    put(r, 2, { t: "s", v: arabic(i) });
    put(r, 3, { t: "n", v: amount(i), z: "#,##0.00" });
    put(r, 4, { t: "n", v: (date(i).getTime() - Date.UTC(1899, 11, 30)) / 86400000, z: "dd/mm/yyyy" });
    put(r, 5, { t: "b", v: i % 2 === 0 });
  }
  ws["!ref"] = `A1:F${rows + 1}`;
  const wb = XLSX.utils.book_new();
  XLSX.utils.book_append_sheet(wb, ws, "Sheet1");
  wb.Workbook = { Views: [{ RTL: true }] };
  XLSX.writeFile(wb, out, { compression: true });
}

async function docx() {
  const d = require("docx");
  const kids = [];
  for (let i = 0; i < rows; i++) {
    if (i % 200 === 0) {
      kids.push(new d.Paragraph({ heading: d.HeadingLevel.HEADING_1, children: [new d.TextRun(`Section ${i}`)] }));
      kids.push(new d.Table({
        rows: Array.from({ length: 20 }, (_, r) => new d.TableRow({
          children: Array.from({ length: 5 }, (_, c) => new d.TableCell({ children: [new d.Paragraph(`r${r}c${c}`)] })),
        })),
      }));
    }
    kids.push(i % 2 === 0
      ? new d.Paragraph({ children: [new d.TextRun(`${name(i)} paid ${amount(i).toFixed(2)} on time. `), new d.TextRun({ text: "Bold part.", bold: true })] })
      : new d.Paragraph({ children: [new d.TextRun(arabic(i))] }));
  }
  const doc = new d.Document({ sections: [{ children: kids }] });
  fs.writeFileSync(out, await d.Packer.toBuffer(doc));
}

async function csv() {
  const { stringify } = require("csv-stringify");
  const s = stringify({ record_delimiter: "\n" });
  const f = fs.createWriteStream(out);
  f.write("﻿");
  s.pipe(f);
  const write = (row) => s.write(row) || new Promise((res) => s.once("drain", res));
  await write(HEAD);
  for (let i = 0; i < rows; i++) {
    const r = write([i, name(i), arabic(i), amount(i).toFixed(2), `2026-${String((i % 12) + 1).padStart(2, "0")}-${String((i % 28) + 1).padStart(2, "0")}`, String(i % 2 === 0)]);
    if (r.then) await r;
  }
  s.end();
  await new Promise((res) => f.on("finish", res));
}

const ver = (p) => JSON.parse(fs.readFileSync(new URL(`./node_modules/${p}/package.json`, import.meta.url))).version;
if (writer === "version") { console.log(JSON.stringify({ exceljs: ver("exceljs"), sheetjs: ver("xlsx"), docx: ver("docx"), "csv-stringify": ver("csv-stringify"), node: process.version })); }
else if (writer === "exceljs-stream") await exceljs(true);
else if (writer === "exceljs") await exceljs(false);
else if (writer === "sheetjs") sheetjs();
else if (writer === "docx") await docx();
else if (writer === "csv-stringify") await csv();
else { console.error("unknown writer " + writer); process.exit(2); }
