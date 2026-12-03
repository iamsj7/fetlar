//! Shapes: a text watermark (as Word writes it, a VML WordArt shape in the header) and an anchored text box
//! (DrawingML `wps:txbx`).

use super::types::{Color, Length};
use super::xml::{attr, num_i};
use crate::error::{invalid, Result};

/// A text watermark such as DRAFT or CONFIDENTIAL, put in a header so it shows behind the text of every
/// page that header is on.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Watermark {
    pub text: String,
    /// Default light grey.
    pub color: Color,
    /// 0 (invisible) to 1 (solid); default one half.
    pub opacity: f32,
    pub font: String,
    /// Diagonal (rising to the right) rather than horizontal. Default true.
    pub diagonal: bool,
}

impl Watermark {
    pub fn new(text: &str) -> Watermark {
        Watermark {
            text: text.into(),
            color: Color::rgb(0xC0C0C0),
            opacity: 0.5,
            font: "Calibri".into(),
            diagonal: true,
        }
    }
    #[must_use]
    pub fn color(mut self, c: Color) -> Self {
        self.color = c;
        self
    }
    #[must_use]
    pub fn opacity(mut self, o: f32) -> Self {
        self.opacity = o;
        self
    }
    #[must_use]
    pub fn font(mut self, f: &str) -> Self {
        self.font = f.into();
        self
    }
    #[must_use]
    pub fn diagonal(mut self, d: bool) -> Self {
        self.diagonal = d;
        self
    }

    pub(super) fn check(&self) -> Result<()> {
        let n = self.text.chars().count();
        if n == 0 || n > 60 {
            return Err(invalid("A watermark's text is 1 to 60 characters"));
        }
        if !(0.0..=1.0).contains(&self.opacity) {
            return Err(invalid("A watermark's opacity is 0 to 1"));
        }
        if self.font.is_empty()
            || self.font.chars().count() > 64
            || self.font.chars().any(|c| c.is_control() || c == '"')
        {
            return Err(invalid("A watermark's font is a font name"));
        }
        if matches!(self.color, Color::Auto) {
            return Err(invalid("A watermark's color is RRGGBB"));
        }
        Ok(())
    }

    /// The run holding the shape; `n` makes its name unique.
    pub(super) fn write(&self, o: &mut Vec<u8>, n: u32) {
        let chars = self.text.chars().count().max(1) as f64;
        let width = (chars * 85.0).clamp(200.0, 470.0);
        let aspect = (chars / 3.0).max(1.0);
        let height = (width / aspect).max(40.0);
        o.extend_from_slice(b"<w:r><w:rPr><w:noProof/></w:rPr><w:pict>");
        o.extend_from_slice(
            b"<v:shapetype id=\"_x0000_t136\" coordsize=\"21600,21600\" o:spt=\"136\" adj=\"10800\" path=\"m@7,l@8,m@5,21600l@6,21600e\"><v:formulas><v:f eqn=\"sum #0 0 10800\"/><v:f eqn=\"prod #0 2 1\"/><v:f eqn=\"sum 21600 0 @1\"/><v:f eqn=\"sum 0 0 @2\"/><v:f eqn=\"sum 21600 0 @3\"/><v:f eqn=\"if @0 @3 0\"/><v:f eqn=\"if @0 21600 @1\"/><v:f eqn=\"if @0 0 @2\"/><v:f eqn=\"if @0 @4 21600\"/><v:f eqn=\"mid @5 @6\"/><v:f eqn=\"mid @8 @5\"/><v:f eqn=\"mid @7 @8\"/><v:f eqn=\"mid @6 @7\"/><v:f eqn=\"sum @6 0 @5\"/></v:formulas><v:path textpathok=\"t\" o:connecttype=\"custom\" o:connectlocs=\"@9,0;@10,10800;@11,21600;@12,10800\" o:connectangles=\"270,180,90,0\"/><v:textpath on=\"t\" fitshape=\"t\"/><v:handles><v:h position=\"#0,bottomRight\" xrange=\"6629,14971\"/></v:handles><o:lock v:ext=\"edit\" text=\"t\" shapetype=\"t\"/></v:shapetype>",
        );
        o.extend_from_slice(b"<v:shape id=\"PowerPlusWaterMarkObject");
        num_i(o, i64::from(n));
        o.extend_from_slice(b"\" o:spid=\"_x0000_s");
        num_i(o, 2048 + i64::from(n));
        o.extend_from_slice(
            b"\" type=\"#_x0000_t136\" style=\"position:absolute;margin-left:0;margin-top:0;width:",
        );
        o.extend_from_slice(format!("{width:.1}pt;height:{height:.1}pt").as_bytes());
        if self.diagonal {
            o.extend_from_slice(b";rotation:315");
        }
        o.extend_from_slice(b";z-index:-251658752;mso-position-horizontal:center;mso-position-horizontal-relative:margin;mso-position-vertical:center;mso-position-vertical-relative:margin\" o:allowincell=\"f\" fillcolor=\"#");
        self.color.write(o);
        o.extend_from_slice(b"\" stroked=\"f\"><v:fill opacity=\"");
        o.extend_from_slice(format!("{:.2}", self.opacity).as_bytes());
        o.extend_from_slice(b"\"/><v:textpath style=\"font-family:&quot;");
        attr(o, &self.font);
        o.extend_from_slice(b"&quot;;font-size:1pt\" string=\"");
        attr(o, &self.text);
        o.extend_from_slice(
            b"\"/><w10:wrap anchorx=\"margin\" anchory=\"margin\"/></v:shape></w:pict></w:r>",
        );
    }
}

/// Where an anchored text box sits between the margins.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TextBoxAlign {
    Left,
    #[default]
    Center,
    Right,
}

/// A text box: a framed area holding paragraphs, anchored at its own paragraph. The text stops above and
/// below it; with `wrap` and a left or right alignment the text wraps around it instead.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct TextBox {
    pub width: Length,
    /// The height it starts with; the box grows to fit its text.
    pub height: Length,
    pub align: TextBoxAlign,
    /// Line color and width; `None` is no line.
    pub border: Option<(Color, Length)>,
    pub shading: Option<Color>,
    pub name: Option<String>,
    /// Space between the frame and the text.
    pub padding: Length,
    /// Let the text wrap around the box (with a left or right alignment) instead of stopping above and
    /// below it.
    pub wrap: bool,
}

impl TextBox {
    pub fn new(width: Length, height: Length) -> TextBox {
        TextBox {
            width,
            height,
            align: TextBoxAlign::Center,
            border: Some((Color::rgb(0x7F7F7F), Length::pt(0.75))),
            shading: None,
            name: None,
            padding: Length::inches(0.1),
            wrap: false,
        }
    }
    #[must_use]
    pub fn align(mut self, a: TextBoxAlign) -> Self {
        self.align = a;
        self
    }
    #[must_use]
    pub fn border(mut self, b: Option<(Color, Length)>) -> Self {
        self.border = b;
        self
    }
    #[must_use]
    pub fn shading(mut self, c: Color) -> Self {
        self.shading = Some(c);
        self
    }
    #[must_use]
    pub fn name(mut self, n: &str) -> Self {
        self.name = Some(n.into());
        self
    }
    #[must_use]
    pub fn padding(mut self, p: Length) -> Self {
        self.padding = p;
        self
    }
    #[must_use]
    pub fn wrap(mut self, w: bool) -> Self {
        self.wrap = w;
        self
    }

    pub(super) fn check(&self) -> Result<()> {
        let w = self.width.0;
        let h = self.height.0;
        if !(720..=31_680).contains(&w) {
            return Err(invalid("A text box is 0.5 to 22 inches wide"));
        }
        if !(360..=31_680).contains(&h) {
            return Err(invalid("A text box is 0.25 to 22 inches high"));
        }
        if !(0..=2880).contains(&self.padding.0) || self.padding.0 * 2 >= w {
            return Err(invalid("A text box's padding is 0 to 2 inches"));
        }
        if let Some((c, bw)) = &self.border {
            if matches!(c, Color::Auto) || !(1..=1440).contains(&bw.0) {
                return Err(invalid(
                    "A text box's border is a color and 0.05 to 72 points",
                ));
            }
        }
        if matches!(self.shading, Some(Color::Auto)) {
            return Err(invalid("A text box's shading is RRGGBB"));
        }
        if let Some(n) = &self.name {
            if n.chars().count() > 100 {
                return Err(invalid("A text box's name is at most 100 characters"));
            }
        }
        Ok(())
    }

    /// Everything before the paragraphs of the box.
    pub(super) fn write_open(&self, o: &mut Vec<u8>, id: u32) {
        let (cx, cy) = (self.width.emu(), self.height.emu());
        let jc: &[u8] = match self.align {
            TextBoxAlign::Left => b"left",
            TextBoxAlign::Center => b"center",
            TextBoxAlign::Right => b"right",
        };
        // distT stays 0: LibreOffice misplaces a top-and-bottom box that has a distance above it.
        o.extend_from_slice(b"<w:p><w:r><mc:AlternateContent><mc:Choice Requires=\"wps\"><w:drawing><wp:anchor distT=\"0\" distB=\"91440\" distL=\"114300\" distR=\"114300\" simplePos=\"0\" relativeHeight=\"251659264\" behindDoc=\"0\" locked=\"0\" layoutInCell=\"1\" allowOverlap=\"0\"><wp:simplePos x=\"0\" y=\"0\"/><wp:positionH relativeFrom=\"margin\"><wp:align>");
        o.extend_from_slice(jc);
        o.extend_from_slice(b"</wp:align></wp:positionH><wp:positionV relativeFrom=\"paragraph\"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx=\"");
        num_i(o, cx);
        o.extend_from_slice(b"\" cy=\"");
        num_i(o, cy);
        o.extend_from_slice(b"\"/><wp:effectExtent l=\"0\" t=\"0\" r=\"0\" b=\"0\"/>");
        if self.wrap && self.align != TextBoxAlign::Center {
            o.extend_from_slice(b"<wp:wrapSquare wrapText=\"bothSides\"/>");
        } else {
            o.extend_from_slice(b"<wp:wrapTopAndBottom/>");
        }
        o.extend_from_slice(b"<wp:docPr id=\"");
        num_i(o, i64::from(id));
        o.extend_from_slice(b"\" name=\"");
        match &self.name {
            Some(n) => attr(o, n),
            None => o.extend_from_slice(format!("Text Box {id}").as_bytes()),
        }
        o.extend_from_slice(b"\"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData uri=\"http://schemas.microsoft.com/office/word/2010/wordprocessingShape\"><wps:wsp><wps:cNvSpPr txBox=\"1\"/><wps:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"");
        num_i(o, cx);
        o.extend_from_slice(b"\" cy=\"");
        num_i(o, cy);
        o.extend_from_slice(b"\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>");
        match self.shading {
            Some(c) => {
                o.extend_from_slice(b"<a:solidFill><a:srgbClr val=\"");
                c.write(o);
                o.extend_from_slice(b"\"/></a:solidFill>");
            }
            None => o.extend_from_slice(b"<a:noFill/>"),
        }
        match &self.border {
            Some((c, w)) => {
                o.extend_from_slice(b"<a:ln w=\"");
                num_i(o, w.emu());
                o.extend_from_slice(b"\"><a:solidFill><a:srgbClr val=\"");
                c.write(o);
                o.extend_from_slice(b"\"/></a:solidFill></a:ln>");
            }
            None => o.extend_from_slice(b"<a:ln><a:noFill/></a:ln>"),
        }
        o.extend_from_slice(b"</wps:spPr><wps:txbx><w:txbxContent>");
    }

    /// Everything after the paragraphs of the box.
    pub(super) fn write_close(&self, o: &mut Vec<u8>) {
        let pad = self.padding.emu();
        o.extend_from_slice(
            b"</w:txbxContent></wps:txbx><wps:bodyPr rot=\"0\" vert=\"horz\" wrap=\"square\"",
        );
        for k in ["lIns", "tIns", "rIns", "bIns"] {
            o.extend_from_slice(format!(" {k}=\"{pad}\"").as_bytes());
        }
        o.extend_from_slice(b" anchor=\"t\" anchorCtr=\"0\"><a:spAutoFit/></wps:bodyPr></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice></mc:AlternateContent></w:r></w:p>");
    }
}
