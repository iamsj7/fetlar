//! writer-bench <xlsx|xlsx-lowmem|fetlar-xlsx|fetlar-xlsx-shared|docx|fetlar-docx|csv|fetlar-csv> <rows> <out>: the same workloads as bench.py.

use std::env;

fn name(i: u64) -> String {
    format!("Customer {i}")
}
fn arabic(i: u64) -> String {
    format!("العميل رقم {i} في الرياض")
}
fn amount(i: u64) -> f64 {
    (i % 10_000) as f64 * 1.25
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = env::args().collect();
    let (kind, rows, out) = (a[1].as_str(), a[2].parse::<u64>()?, a[3].as_str());
    match kind {
        "xlsx" | "xlsx-lowmem" => {
            use rust_xlsxwriter::{ExcelDateTime, Format, Workbook};
            let mut wb = Workbook::new();
            let money = Format::new().set_num_format("#,##0.00");
            let date = Format::new().set_num_format("dd/mm/yyyy");
            let ws = if kind == "xlsx-lowmem" { wb.add_worksheet_with_constant_memory()? } else { wb.add_worksheet() };
            ws.set_right_to_left(true);
            for (c, h) in ["id", "name", "الاسم", "amount", "date", "paid"].iter().enumerate() {
                ws.write_string(0, c as u16, *h)?;
            }
            for i in 0..rows {
                let r = (i + 1) as u32;
                ws.write_number(r, 0, i as f64)?;
                ws.write_string(r, 1, name(i))?;
                ws.write_string(r, 2, arabic(i))?;
                ws.write_number_with_format(r, 3, amount(i), &money)?;
                let d = ExcelDateTime::from_ymd(2026, (i % 12 + 1) as u8, (i % 28 + 1) as u8)?;
                ws.write_datetime_with_format(r, 4, d, &date)?;
                ws.write_boolean(r, 5, i % 2 == 0)?;
            }
            wb.save(out)?;
        }
        "fetlar-xlsx" | "fetlar-xlsx-shared" => {
            use fetlar::write::xlsx::{SheetOptions, StringMode, Style, XlsxOptions, XlsxWriter};
            use fetlar::write::{Cell, DateTime};
            let mode = if kind == "fetlar-xlsx" { StringMode::Inline } else { StringMode::Shared };
            let mut w = XlsxWriter::new(std::io::BufWriter::new(std::fs::File::create(out)?), XlsxOptions::default().strings(mode).compression(env::var("FETLAR_LEVEL").ok().and_then(|v| v.parse().ok()).unwrap_or(XlsxOptions::default().compression)))?;
            let money = w.add_style(&Style::new().num_format("#,##0.00"))?;
            let date = w.add_style(&Style::new().num_format("dd/mm/yyyy"))?;
            w.add_sheet("Sheet1", SheetOptions::new().rtl())?;
            w.write_cells(["id", "name", "الاسم", "amount", "date", "paid"].map(Cell::Text))?;
            let dflt = fetlar::write::xlsx::StyleId::DEFAULT;
            for i in 0..rows {
                let n = name(i);
                let a = arabic(i);
                let d = DateTime::date(2026, (i % 12 + 1) as u16 as u8, (i % 28 + 1) as u8)?;
                w.write_styled_cells([
                    (Cell::Int(i as i64), dflt),
                    (Cell::Text(&n), dflt),
                    (Cell::Text(&a), dflt),
                    (Cell::Float(amount(i)), money),
                    (Cell::DateTime(d), date),
                    (Cell::Bool(i % 2 == 0), dflt),
                ])?;
            }
            w.finish()?;
        }
        "docx" => {
            use docx_rs::{Docx, Paragraph, Run, Table, TableCell, TableRow};
            let mut d = Docx::new();
            for i in 0..rows {
                if i % 200 == 0 {
                    d = d.add_paragraph(Paragraph::new().add_run(Run::new().add_text(format!("Section {i}"))).style("Heading1"));
                    let trs: Vec<TableRow> = (0..20)
                        .map(|r| TableRow::new((0..5).map(|c| TableCell::new().add_paragraph(Paragraph::new().add_run(Run::new().add_text(format!("r{r}c{c}"))))).collect()))
                        .collect();
                    d = d.add_table(Table::new(trs));
                }
                let p = if i % 2 == 0 {
                    Paragraph::new().add_run(Run::new().add_text(format!("{} paid {:.2} on time. ", name(i), amount(i)))).add_run(Run::new().add_text("Bold part.").bold())
                } else {
                    Paragraph::new().add_run(Run::new().add_text(arabic(i)))
                };
                d = d.add_paragraph(p);
            }
            let f = std::fs::File::create(out)?;
            d.build().pack(f)?;
        }
        "fetlar-docx" => {
            use fetlar::write::docx::{CellFormat, DocxOptions, DocxWriter, ParaFormat, RowFormat, RunFormat, TableFormat};
            let level = env::var("FETLAR_LEVEL").ok().and_then(|v| v.parse().ok()).unwrap_or(DocxOptions::default().compression);
            let mut w = DocxWriter::new(std::io::BufWriter::new(std::fs::File::create(out)?), DocxOptions::default().compression(level))?;
            let plain = RunFormat::new();
            let bold = RunFormat::new().bold(true);
            let rtl_run = RunFormat::new().rtl(true);
            let normal = ParaFormat::new();
            let rtl = ParaFormat::new().rtl();
            let head = ParaFormat::new().style("Heading1");
            let grid = TableFormat::with_columns(5).style("TableGrid");
            let (cell, row) = (CellFormat::new(), RowFormat::new());
            for i in 0..rows {
                if i % 200 == 0 {
                    w.text_paragraph(&head, &format!("Section {i}"), &plain)?;
                    w.begin_table(&grid)?;
                    for r in 0..20 {
                        w.begin_row(&row)?;
                        for c in 0..5 {
                            w.begin_cell(&cell)?;
                            w.text_paragraph(&normal, &format!("r{r}c{c}"), &plain)?;
                            w.end_cell()?;
                        }
                        w.end_row()?;
                    }
                    w.end_table()?;
                }
                if i % 2 == 0 {
                    w.begin_paragraph(&normal)?;
                    w.text(&format!("{} paid {:.2} on time. ", name(i), amount(i)), &plain)?;
                    w.text("Bold part.", &bold)?;
                    w.end_paragraph()?;
                } else {
                    w.text_paragraph(&rtl, &arabic(i), &rtl_run)?;
                }
            }
            w.finish()?;
        }
        "csv" => {
            let mut w = csv::Writer::from_path(out)?;
            w.write_record(["id", "name", "الاسم", "amount", "date", "paid"])?;
            for i in 0..rows {
                w.write_record([
                    i.to_string(),
                    name(i),
                    arabic(i),
                    format!("{:.2}", amount(i)),
                    format!("2026-{:02}-{:02}", i % 12 + 1, i % 28 + 1),
                    (i % 2 == 0).to_string(),
                ])?;
            }
            w.flush()?;
        }
        "fetlar-csv" => {
            use fetlar::write::csv::{CsvOptions, CsvWriter};
            let mut w = CsvWriter::new(std::fs::File::create(out)?, CsvOptions::default())?;
            w.write_row(["id", "name", "الاسم", "amount", "date", "paid"])?;
            for i in 0..rows {
                w.write_row([
                    i.to_string(),
                    name(i),
                    arabic(i),
                    format!("{:.2}", amount(i)),
                    format!("2026-{:02}-{:02}", i % 12 + 1, i % 28 + 1),
                    (i % 2 == 0).to_string(),
                ])?;
            }
            w.finish()?;
        }
        _ => return Err(format!("unknown kind {kind}").into()),
    }
    Ok(())
}
