// docxtemplater (open-source core only, no paid modules): fill a template once (report) or once per record (letters).
//   node case-fill.mjs report TEMPLATE.docx DATA.json OUT.docx
//   node case-fill.mjs letters TEMPLATE.docx DATA.json OUTDIR      (DATA.json is {"people": [...], ...})
import { createRequire } from "node:module";
import fs from "node:fs";
import path from "node:path";
const require = createRequire(import.meta.url);
const PizZip = require("pizzip");
const Docxtemplater = require("docxtemplater");

const [mode, tpl, dataFile, out] = process.argv.slice(2);
const content = fs.readFileSync(tpl);
const data = JSON.parse(fs.readFileSync(dataFile, "utf8"));
const render = (d) => {
  const doc = new Docxtemplater(new PizZip(content), { paragraphLoop: true, linebreaks: true });
  doc.render(d);
  return doc.getZip().generate({ type: "nodebuffer", compression: "DEFLATE", compressionOptions: { level: 4 } });
};
if (mode === "report") {
  fs.writeFileSync(out, render(data));
} else {
  fs.mkdirSync(out, { recursive: true });
  for (const p of data.people) {
    fs.writeFileSync(path.join(out, `letter-${p.id}.docx`), render({ ...data, ...p }));
  }
}
