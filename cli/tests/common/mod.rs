//! Shared test helpers.
#![allow(dead_code)]

use std::ops::Deref;
use std::path::PathBuf;

/// A folder in the system temporary folder that is deleted when this value is
/// dropped, including when the test panics.
pub struct TempDir(PathBuf);

impl TempDir {
    /// A fresh, empty folder at `path` (anything already there is removed first).
    pub fn at(path: PathBuf) -> TempDir {
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp folder");
        TempDir(path)
    }

    /// Like `at`, with the path resolved (macOS /var is a link to /private/var).
    pub fn resolved(path: PathBuf) -> TempDir {
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp folder");
        TempDir(std::fs::canonicalize(&path).expect("canonicalize"))
    }
}

impl Deref for TempDir {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl AsRef<std::path::Path> for TempDir {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A minimal valid TrueType file (head, name and OS/2 tables, no outlines) for tests that embed fonts.
pub fn test_font(family: &str, sub: &str, fs_type: u16, bold: bool, italic: bool) -> Vec<u8> {
    let utf16 = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(u16::to_be_bytes).collect() };
    let recs = [(1u16, utf16(family)), (2, utf16(sub))];
    let mut name = vec![0, 0, 0, recs.len() as u8, 0, (6 + 12 * recs.len()) as u8];
    let mut off = 0u16;
    for (id, s) in &recs {
        for v in [3u16, 1, 0x409, *id, s.len() as u16, off] {
            name.extend_from_slice(&v.to_be_bytes());
        }
        off += s.len() as u16;
    }
    for (_, s) in &recs {
        name.extend_from_slice(s);
    }
    let mut head = vec![0u8; 54];
    head[44..46].copy_from_slice(&(u16::from(bold) | (u16::from(italic) << 1)).to_be_bytes());
    let mut os2 = vec![0u8; 78];
    os2[8..10].copy_from_slice(&fs_type.to_be_bytes());
    os2[62..64].copy_from_slice(&(u16::from(italic) | (u16::from(bold) << 5)).to_be_bytes());
    let tables: [(&[u8; 4], Vec<u8>); 3] = [(b"OS/2", os2), (b"head", head), (b"name", name)];
    let mut out = vec![0, 1, 0, 0, 0, 3, 0, 32, 0, 1, 0, 0];
    let mut pos = 12 + 16 * 3;
    let mut body = Vec::new();
    for (tag, t) in &tables {
        out.extend_from_slice(*tag);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(pos as u32).to_be_bytes());
        out.extend_from_slice(&(t.len() as u32).to_be_bytes());
        body.extend_from_slice(t);
        pos += t.len();
    }
    out.extend_from_slice(&body);
    out
}

/// Stop a server the way AI tools do: SIGTERM first (so it can tidy up), then a kill if it does not end.
pub fn stop(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < until {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A one-slide deck holding the invoice approval flow: six boxes, a decision with Yes/No labels and six
/// connectors glued to them.
pub fn invoice_pptx() -> Vec<u8> {
    use std::io::Write;
    const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
    const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let sp = |id: u32, text: &str, x: i64, y: i64, prst: &str| {
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="S{id}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="2000000" cy="800000"/></a:xfrm><a:prstGeom prst="{prst}"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#
        )
    };
    let tb = |id: u32, text: &str, x: i64, y: i64| {
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="T{id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="400000" cy="250000"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#
        )
    };
    let cxn = |id: u32, x: i64, y: i64, w: i64, h: i64, flip: &str, a: u32, b: u32| {
        format!(
            r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="{id}" name="C{id}"/><p:cNvCxnSpPr><a:stCxn id="{a}" idx="2"/><a:endCxn id="{b}" idx="0"/></p:cNvCxnSpPr><p:nvPr/></p:nvCxnSpPr><p:spPr><a:xfrm {flip}><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="straightConnector1"><a:avLst/></a:prstGeom><a:ln><a:tailEnd type="triangle"/></a:ln></p:spPr></p:cxnSp>"#
        )
    };
    let title = r#"<p:sp><p:nvSpPr><p:cNvPr id="1" name="Title"/><p:cNvSpPr/><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:spPr><a:xfrm><a:off x="500000" y="100000"/><a:ext cx="8000000" cy="200000"/></a:xfrm></p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:t>Invoice approval</a:t></a:r></a:p></p:txBody></p:sp>"#;
    let body = [
        title.to_string(),
        sp(2, "Invoice received", 4_000_000, 1_000_000, "rect"),
        sp(3, "Check against PO", 4_000_000, 2_100_000, "rect"),
        sp(4, "Over 10,000?", 4_000_000, 3_200_000, "flowChartDecision"),
        sp(5, "Manager approves", 1_500_000, 4_400_000, "rect"),
        sp(6, "CFO approves", 6_500_000, 4_400_000, "rect"),
        sp(7, "Pay invoice", 4_000_000, 5_700_000, "rect"),
        tb(8, "No", 3_000_000, 3_875_000),
        tb(9, "Yes", 6_350_000, 3_875_000),
        cxn(10, 5_000_000, 1_800_000, 0, 300_000, "", 2, 3),
        cxn(11, 5_000_000, 2_900_000, 0, 300_000, "", 3, 4),
        cxn(
            12,
            2_500_000,
            3_600_000,
            1_500_000,
            800_000,
            r#"flipH="1""#,
            4,
            5,
        ),
        cxn(13, 6_000_000, 3_600_000, 1_500_000, 800_000, "", 4, 6),
        cxn(14, 2_500_000, 5_200_000, 2_500_000, 500_000, "", 5, 7),
        cxn(
            15,
            5_000_000,
            5_200_000,
            2_500_000,
            500_000,
            r#"flipH="1""#,
            6,
            7,
        ),
    ]
    .concat();
    let rels = |items: &str| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{items}</Relationships>"#
        )
    };
    let rt = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let parts = [
        (
            "[Content_Types].xml",
            r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#
                .to_string(),
        ),
        (
            "_rels/.rels",
            rels(&format!(
                r#"<Relationship Id="r1" Type="{rt}/officeDocument" Target="ppt/presentation.xml"/>"#
            )),
        ),
        (
            "ppt/presentation.xml",
            format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}"><p:sldIdLst><p:sldId id="256" r:id="r1"/></p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rels(&format!(
                r#"<Relationship Id="r1" Type="{rt}/slide" Target="slides/slide1.xml"/>"#
            )),
        ),
        (
            "ppt/slides/slide1.xml",
            format!(
                r#"<p:sld xmlns:p="{P}" xmlns:a="{A}" xmlns:r="{R}"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="0" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{body}</p:spTree></p:cSld></p:sld>"#
            ),
        ),
    ];
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default();
        for (name, content) in parts {
            z.start_file(name, o).expect("zip entry");
            z.write_all(content.as_bytes()).expect("zip write");
        }
        z.finish().expect("zip finish");
    }
    buf.into_inner()
}

/// A one-slide deck whose slide shows a footer ("Deck footer"), a date ("12/03/2011") and a slide
/// number (the deck starts at 417) in its own placeholders.
#[allow(dead_code)]
pub fn numbered_pptx() -> Vec<u8> {
    use std::io::Write;
    const P: &str = "http://schemas.openxmlformats.org/presentationml/2006/main";
    const A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
    const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let ph = |typ: &str, para: &str| {
        format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="9" name="{typ}"/><p:cNvSpPr/><p:nvPr><p:ph type="{typ}"/></p:nvPr></p:nvSpPr><p:txBody>{para}</p:txBody></p:sp>"#
        )
    };
    let shapes = format!(
        "{}{}{}",
        ph("ftr", "<a:p><a:r><a:t>Deck footer</a:t></a:r></a:p>"),
        ph(
            "dt",
            r#"<a:p><a:fld id="{1}" type="datetime1"><a:t>12/03/2011</a:t></a:fld></a:p>"#
        ),
        ph(
            "sldNum",
            r#"<a:p><a:fld id="{2}" type="slidenum"><a:t>‹#›</a:t></a:fld></a:p>"#
        ),
    );
    let rel = |id: &str, typ: &str, target: &str| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{typ}" Target="{target}"/></Relationships>"#
        )
    };
    let parts = [
        (
            "_rels/.rels",
            rel("r1", "officeDocument", "ppt/presentation.xml"),
        ),
        (
            "ppt/presentation.xml",
            format!(
                r#"<p:presentation xmlns:p="{P}" xmlns:r="{R}" firstSlideNum="417"><p:sldIdLst><p:sldId id="256" r:id="r1"/></p:sldIdLst></p:presentation>"#
            ),
        ),
        (
            "ppt/_rels/presentation.xml.rels",
            rel("r1", "slide", "slides/slide1.xml"),
        ),
        (
            "ppt/slides/slide1.xml",
            format!(
                r#"<p:sld xmlns:p="{P}" xmlns:a="{A}"><p:cSld><p:spTree><p:sp><p:txBody><a:p><a:r><a:t>Body words</a:t></a:r></a:p></p:txBody></p:sp>{shapes}</p:spTree></p:cSld></p:sld>"#
            ),
        ),
    ];
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default();
        z.start_file("[Content_Types].xml", o).unwrap();
        z.write_all(br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#).unwrap();
        for (name, body) in &parts {
            z.start_file(*name, o).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}
