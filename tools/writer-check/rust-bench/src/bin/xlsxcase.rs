//! xlsxcase <case.json> <out.xlsx>: writes an xlsx case with rust_xlsxwriter (public API only). Exit 3: unsupported.

use rust_xlsxwriter::*;
use serde_json::Value as J;
use std::collections::HashMap;

struct Unsupported(String);
type R<T> = Result<T, Box<dyn std::error::Error>>;

fn no<T>(m: &str) -> R<T> {
    Err(Box::new(std::io::Error::new(std::io::ErrorKind::Unsupported, m.to_string())))
}

fn rgb(s: &str) -> Color {
    Color::RGB(u32::from_str_radix(s, 16).unwrap_or(0))
}

fn a1(r: &str) -> (u32, u16) {
    let split = r.find(|c: char| c.is_ascii_digit()).unwrap();
    let (col, row) = r.split_at(split);
    let c = col.bytes().fold(0u32, |a, b| a * 26 + (b - b'A' + 1) as u32);
    (row.parse::<u32>().unwrap() - 1, (c - 1) as u16)
}

fn range(r: &str) -> (u32, u16, u32, u16) {
    let (a, b) = r.split_once(':').unwrap_or((r, r));
    let (r1, c1) = a1(a);
    let (r2, c2) = a1(b);
    (r1, c1, r2, c2)
}

fn border(s: &str) -> FormatBorder {
    match s {
        "thin" => FormatBorder::Thin,
        "medium" => FormatBorder::Medium,
        "dashed" => FormatBorder::Dashed,
        "dotted" => FormatBorder::Dotted,
        "thick" => FormatBorder::Thick,
        "double" => FormatBorder::Double,
        _ => FormatBorder::Hair,
    }
}

fn format_of(cell: &J, text: &str) -> Option<Format> {
    let mut f = Format::new();
    let mut used = false;
    let st = &cell["style"];
    if let Some(n) = cell["fmt"].as_str() {
        f = f.set_num_format(n);
        used = true;
    }
    let font = &st["font"];
    if font["bold"].as_bool() == Some(true) || cell["bold"].as_bool() == Some(true) {
        f = f.set_bold();
        used = true;
    }
    if font["italic"].as_bool() == Some(true) {
        f = f.set_italic();
        used = true;
    }
    match font["underline"].as_str() {
        Some("single") => { f = f.set_underline(FormatUnderline::Single); used = true; }
        Some("double") => { f = f.set_underline(FormatUnderline::Double); used = true; }
        _ => {}
    }
    if font["strike"].as_bool() == Some(true) { f = f.set_font_strikethrough(); used = true; }
    if let Some(s) = font["size"].as_f64() { f = f.set_font_size(s); used = true; }
    if let Some(n) = font["name"].as_str() { f = f.set_font_name(n); used = true; }
    if let Some(c) = font["color"].as_str() { f = f.set_font_color(rgb(c)); used = true; }
    if let Some(c) = st["fill"].as_str() {
        f = f.set_pattern(FormatPattern::Solid).set_foreground_color(rgb(c)).set_background_color(rgb(c));
        used = true;
    }
    for side in ["left", "right", "top", "bottom"] {
        let b = if st["border"][side].is_object() { &st["border"][side] } else { &st["border"]["all"] };
        if let Some(sty) = b["style"].as_str() {
            f = match side {
                "left" => f.set_border_left(border(sty)),
                "right" => f.set_border_right(border(sty)),
                "top" => f.set_border_top(border(sty)),
                _ => f.set_border_bottom(border(sty)),
            };
            if let Some(c) = b["color"].as_str() {
                f = match side {
                    "left" => f.set_border_left_color(rgb(c)),
                    "right" => f.set_border_right_color(rgb(c)),
                    "top" => f.set_border_top_color(rgb(c)),
                    _ => f.set_border_bottom_color(rgb(c)),
                };
            }
            used = true;
        }
    }
    let al = &st["align"];
    if let Some(h) = al["h"].as_str() {
        f = f.set_align(match h { "left" => FormatAlign::Left, "right" => FormatAlign::Right, "center_across" => FormatAlign::CenterAcross, _ => FormatAlign::Center });
        used = true;
    }
    if let Some(v) = al["v"].as_str() {
        f = f.set_align(match v { "top" => FormatAlign::Top, "bottom" => FormatAlign::Bottom, _ => FormatAlign::VerticalCenter });
        used = true;
    }
    if al["wrap"].as_bool() == Some(true) || text.contains('\n') { f = f.set_text_wrap(); used = true; }
    if let Some(i) = al["indent"].as_u64() { f = f.set_indent(i as u8); used = true; }
    match &al["rotation"] {
        J::String(s) if s == "stacked" => { f = f.set_rotation(270); used = true; }
        J::Number(n) => { f = f.set_rotation(n.as_i64().unwrap() as i16); used = true; }
        _ => {}
    }
    if al["shrink"].as_bool() == Some(true) { f = f.set_shrink(); used = true; }
    if al["rtl"].as_bool() == Some(true) { f = f.set_reading_direction(2); used = true; }
    used.then_some(f)
}

fn run(case: &J, out: &str) -> R<()> {
    let empty: Vec<J> = vec![];
    let mut wb = Workbook::new();
    for sh in case["sheets"].as_array().unwrap() {
        let ws = wb.add_worksheet();
        ws.set_name(sh["name"].as_str().unwrap())?;
        if sh["rtl"].as_bool() == Some(true) { ws.set_right_to_left(true); }
        if let Some(f) = sh["freeze"].as_array() {
            ws.set_freeze_panes(f[0].as_u64().unwrap() as u32, f[1].as_u64().unwrap() as u16)?;
        }
        for (i, c) in sh["cols"].as_array().unwrap_or(&empty).iter().enumerate() {
            if let Some(w) = c["width"].as_f64() { ws.set_column_width(i as u16, w)?; }
        }
        for i in sh["hidden_cols"].as_array().unwrap_or(&empty) { ws.set_column_hidden(i.as_u64().unwrap() as u16)?; }
        let merged: Vec<&str> = sh["merges"].as_array().unwrap_or(&empty).iter().filter_map(|m| m.as_str()).collect();
        for (r, row) in sh["rows"].as_array().unwrap().iter().enumerate() {
            for (c, cell) in row.as_array().unwrap().iter().enumerate() {
                let (r, c) = (r as u32, c as u16);
                let v = &cell["v"];
                let text = v.as_str().unwrap_or("");
                let fmt = format_of(cell, text);
                let t = cell["t"].as_str().unwrap_or("");
                if t == "error" && cell["f"].is_null() { return no("error values"); }
                if merged.iter().any(|m| { let (r1, c1, _, _) = range(m); r1 == r && c1 == c }) { continue; }
                let blank = Format::new();
                let f = fmt.as_ref().unwrap_or(&blank);
                if let Some(formula) = cell["f"].as_str() {
                    let res = if let Some(b) = v.as_bool() { (if b { "TRUE" } else { "FALSE" }).to_string() } else if v.is_string() { text.to_string() } else if v.is_null() { String::new() } else { v.to_string() };
                    ws.write_formula_with_format(r, c, Formula::new(formula).set_result(res), f)?;
                } else if let Some(l) = cell["link"].as_object() {
                    let url = match l.get("url").and_then(|u| u.as_str()) {
                        Some(u) => Url::new(u),
                        None => Url::new(format!("internal:'{}'!{}", l["sheet"].as_str().unwrap(), l["cell"].as_str().unwrap())),
                    };
                    ws.write_url_with_text(r, c, url, text)?;
                    if fmt.is_some() { ws.set_cell_format(r, c, f)?; }
                } else if t == "date" {
                    let d = ExcelDateTime::parse_from_str(text)?;
                    let df = fmt.clone().unwrap_or_else(|| Format::new().set_num_format("yyyy-mm-dd"));
                    ws.write_datetime_with_format(r, c, d, &df)?;
                } else {
                    match v {
                        J::Null => { ws.write_blank(r, c, f)?; }
                        J::Bool(b) => { ws.write_boolean_with_format(r, c, *b, f)?; }
                        J::Number(n) => { ws.write_number_with_format(r, c, n.as_f64().unwrap(), f)?; }
                        J::String(s) => { ws.write_string_with_format(r, c, s, f)?; }
                        _ => return no("cell value type"),
                    }
                }
                if let Some(n) = cell["comment"].as_str() { ws.insert_note(r, c, &Note::new(n))?; }
            }
        }
        for m in &merged {
            let (r1, c1, r2, c2) = range(m);
            let cell = &sh["rows"][r1 as usize][c1 as usize];
            let text = cell["v"].as_str().unwrap_or("");
            let blank = Format::new();
            let f = format_of(cell, text);
            ws.merge_range(r1, c1, r2, c2, text, f.as_ref().unwrap_or(&blank))?;
        }
        if let Some(h) = sh["row_heights"].as_object() {
            for (r, v) in h { ws.set_row_height(r.parse::<u32>().unwrap() - 1, v.as_f64().unwrap())?; }
        }
        for r in sh["hidden_rows"].as_array().unwrap_or(&empty) { ws.set_row_hidden(r.as_u64().unwrap() as u32 - 1)?; }
        if let Some(gs) = sh["outline_rows"].as_array() {
            // group_rows sets the level of each row in the range; apply outer levels first so inner ones stack.
            let mut gs: Vec<&J> = gs.iter().collect();
            gs.sort_by_key(|g| g["level"].as_u64());
            let mut level: HashMap<u32, u8> = HashMap::new();
            for g in gs {
                if g["collapsed"].as_bool() == Some(true) { return no("collapsed outline rows"); }
                let (a, b) = (g["from"].as_u64().unwrap() as u32 - 1, g["to"].as_u64().unwrap() as u32 - 1);
                for r in a..=b {
                    *level.entry(r).or_insert(0) += 1;
                }
                ws.group_rows(a, b)?;
                if g["hidden"].as_bool() == Some(true) { for r in a..=b { ws.set_row_hidden(r)?; } }
            }
        }
        if let Some(a) = sh["autofilter"].as_str() { let (r1, c1, r2, c2) = range(a); ws.autofilter(r1, c1, r2, c2)?; }
        for t in sh["tables"].as_array().unwrap_or(&empty) {
            let (r1, c1, r2, c2) = range(t["range"].as_str().unwrap());
            let cols: Vec<TableColumn> = t["columns"].as_array().unwrap().iter().map(|h| TableColumn::new().set_header(h.as_str().unwrap())).collect();
            let style = match t["style"].as_str().unwrap_or("") {
                "Table Style Medium 2" => TableStyle::Medium2,
                "Table Style Medium 9" => TableStyle::Medium9,
                _ => return no("table style"),
            };
            ws.add_table(r1, c1, r2, c2, &Table::new().set_name(t["name"].as_str().unwrap()).set_style(style).set_columns(&cols))?;
        }
        for v in sh["validations"].as_array().unwrap_or(&empty) {
            let (r1, c1, r2, c2) = range(v["range"].as_str().unwrap());
            let mut dv = if v["type"] == "list" {
                let items: Vec<String> = v["source"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect();
                DataValidation::new().allow_list_strings(&items)?
            } else {
                DataValidation::new().allow_whole_number(DataValidationRule::Between(v["min"].as_i64().unwrap() as i32, v["max"].as_i64().unwrap() as i32))
            };
            if let Some(e) = v["error"].as_str() { dv = dv.set_error_title("Invalid")?.set_error_message(e)?; }
            ws.add_data_validation(r1, c1, r2, c2, &dv)?;
        }
        for cf in sh["cond_formats"].as_array().unwrap_or(&empty) {
            let (r1, c1, r2, c2) = range(cf["range"].as_str().unwrap());
            match cf["type"].as_str().unwrap() {
                "cell" => {
                    let mut fm = Format::new();
                    if let Some(c) = cf["font_color"].as_str() { fm = fm.set_font_color(rgb(c)); }
                    if let Some(c) = cf["fill"].as_str() { fm = fm.set_background_color(rgb(c)); }
                    let op = cf["op"].as_str().unwrap();
                    macro_rules! rule { ($v:expr) => {{
                        let r = match op { "=" => ConditionalFormatCellRule::EqualTo($v), ">" => ConditionalFormatCellRule::GreaterThan($v),
                            "<" => ConditionalFormatCellRule::LessThan($v), ">=" => ConditionalFormatCellRule::GreaterThanOrEqualTo($v),
                            "<=" => ConditionalFormatCellRule::LessThanOrEqualTo($v), "<>" | "!=" => ConditionalFormatCellRule::NotEqualTo($v),
                            _ => return no("conditional format operator") };
                        ConditionalFormatCell::new().set_rule(r).set_format(fm.clone())
                    }}; }
                    if let Some(s) = cf["value"].as_str() { ws.add_conditional_format(r1, c1, r2, c2, &rule!(s))?; }
                    else { ws.add_conditional_format(r1, c1, r2, c2, &rule!(cf["value"].as_f64().unwrap()))?; }
                }
                "color_scale" => {
                    let cs: Vec<Color> = cf["colors"].as_array().unwrap().iter().map(|c| rgb(c.as_str().unwrap())).collect();
                    let scale = ConditionalFormat3ColorScale::new().set_minimum_color(cs[0]).set_midpoint_color(cs[1]).set_maximum_color(cs[2]);
                    ws.add_conditional_format(r1, c1, r2, c2, &scale)?;
                }
                _ => return no("conditional format type"),
            }
        }
        if let Some(p) = sh["print"].as_object() {
            if p.get("orientation").and_then(|o| o.as_str()) == Some("landscape") { ws.set_landscape(); } else { ws.set_portrait(); }
            if let Some(n) = p.get("paper").and_then(|n| n.as_u64()) { ws.set_paper_size(n as u8); }
            if p.get("fit_width").and_then(|b| b.as_bool()) == Some(true) { ws.set_print_fit_to_pages(1, 0); }
            if let Some(r) = p.get("repeat_rows").and_then(|r| r.as_array()) { ws.set_repeat_rows(r[0].as_u64().unwrap() as u32 - 1, r[1].as_u64().unwrap() as u32 - 1)?; }
            if let Some(m) = p.get("margins") { ws.set_margins(m["left"].as_f64().unwrap(), m["right"].as_f64().unwrap(), m["top"].as_f64().unwrap(), m["bottom"].as_f64().unwrap(), 0.3, 0.3); }
            if let Some(h) = p.get("header").and_then(|h| h.as_str()) { ws.set_header(h); }
            if let Some(h) = p.get("footer").and_then(|h| h.as_str()) { ws.set_footer(h); }
            if let Some(a) = p.get("area").and_then(|a| a.as_str()) { let (r1, c1, r2, c2) = range(a); ws.set_print_area(r1, c1, r2, c2)?; }
            if let Some(b) = p.get("h_breaks").and_then(|b| b.as_array()) { let v: Vec<u32> = b.iter().map(|x| x.as_u64().unwrap() as u32).collect(); ws.set_page_breaks(&v)?; }
            if let Some(b) = p.get("v_breaks").and_then(|b| b.as_array()) { let v: Vec<u32> = b.iter().map(|x| x.as_u64().unwrap() as u32).collect(); ws.set_vertical_page_breaks(&v)?; }
        }
    }
    for n in case["names"].as_array().unwrap_or(&empty) {
        wb.define_name(n["name"].as_str().unwrap(), n["ref"].as_str().unwrap())?;
    }
    wb.save(out)?;
    Ok(())
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let case: J = serde_json::from_str(&std::fs::read_to_string(&a[1]).unwrap()).unwrap();
    if let Err(e) = run(&case, &a[2]) {
        let unsupported = e.downcast_ref::<std::io::Error>().map(|x| x.kind() == std::io::ErrorKind::Unsupported).unwrap_or(false);
        eprintln!("{e}");
        std::process::exit(if unsupported { 3 } else { 1 });
    }
    let _ = Unsupported(String::new());
}
