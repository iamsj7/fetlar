//! A streaming CSV writer (RFC 4180) that Excel opens correctly, Arabic and other right-to-left text
//! included.
//!
//! ```
//! use fetlar::write::csv::{CsvOptions, CsvWriter};
//!
//! let mut w = CsvWriter::new(Vec::new(), CsvOptions::default()).unwrap();
//! w.write_row(["name", "note"]).unwrap();
//! w.write_row(["Sara, Jr.", "said \"hi\""]).unwrap();
//! let bytes = w.finish().unwrap();
//! assert_eq!(bytes, b"\xEF\xBB\xBFname,note\r\n\"Sara, Jr.\",\"said \"\"hi\"\"\"\r\n");
//! ```
//!
//! A field is quoted only when it holds the delimiter, a double quote, CR or LF; inner quotes are doubled.
//! Leading and trailing spaces are data and are kept. A row whose only field is empty is written as `""`,
//! because an empty line would read back as no row at all.

use super::Cell;
use crate::error::{invalid, Error, Result};
use std::borrow::Cow;
use std::io::Write;

/// How text is encoded in the output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum Encoding {
    /// UTF-8 (the default).
    #[default]
    Utf8,
    /// UTF-16 little endian. Excel opens it too; a tab delimiter is the convention there, but the
    /// delimiter is set separately.
    Utf16Le,
}

/// How rows end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum LineEnding {
    /// `\r\n`, as RFC 4180 says (the default).
    #[default]
    Crlf,
    /// `\n`.
    Lf,
}

/// What the CSV looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CsvOptions {
    /// Field delimiter: one ASCII punctuation character, space or tab (and not `'` when `guard_formulas` is
    /// on; see [`validate`](Self::validate)). Default `,`.
    pub delimiter: u8,
    /// Start with a byte order mark (EF BB BF for UTF-8, FF FE for UTF-16 LE). Default `true`: Excel
    /// needs it to read UTF-8 as UTF-8, so Arabic does not turn into mojibake.
    pub bom: bool,
    /// Row terminator. Default CRLF.
    pub line_ending: LineEnding,
    /// Output encoding. Default UTF-8.
    pub encoding: Encoding,
    /// Formula-injection guard. Default `false`, because it changes the data.
    ///
    /// When on, a field that starts with `=`, `+`, `-`, `@`, tab or CR gets a `'` in front, so a
    /// spreadsheet shows it as text instead of running it. A field that is a plain number (`-3`, `+1.5`,
    /// `-.5e3`) is left alone: negative numbers are common data and are not a formula.
    ///
    /// Also, with the guard on, a field containing `,`, `;` or a tab is always quoted, whatever the
    /// delimiter: spreadsheets in some locales split on `;` (or tab) and would turn `x;=HYPERLINK(...)`
    /// into a live formula.
    ///
    /// The promise: spreadsheet programs that parse CSV quoting (Excel, LibreOffice, Google Sheets) show
    /// these fields as text. It does not sanitise text for tools that split on separators without honouring
    /// quotes.
    pub guard_formulas: bool,
}

impl Default for CsvOptions {
    fn default() -> Self {
        CsvOptions {
            delimiter: b',',
            bom: true,
            line_ending: LineEnding::Crlf,
            encoding: Encoding::Utf8,
            guard_formulas: false,
        }
    }
}

impl CsvOptions {
    /// Check the options. The delimiter must be a single ASCII punctuation or space character or a tab:
    /// not a quote, CR, LF, another control character, a letter or a digit, and not `'` while the formula
    /// guard is on (its prefix would split the field). Fails with [`Error::Invalid`].
    pub fn validate(&self) -> Result<()> {
        let d = self.delimiter;
        if !d.is_ascii()
            || d.is_ascii_alphanumeric()
            || (d.is_ascii_control() && d != b'\t')
            || d == b'"'
        {
            return Err(invalid(
                "The CSV delimiter must be a tab, a space or an ASCII punctuation character other than a quote",
            ));
        }
        if self.guard_formulas && d == b'\'' {
            return Err(invalid(
                "The CSV delimiter can't be ' while the formula guard is on",
            ));
        }
        Ok(())
    }

    /// Set [`delimiter`](Self::delimiter).
    #[must_use]
    pub fn delimiter(mut self, delimiter: u8) -> Self {
        self.delimiter = delimiter;
        self
    }

    /// Set [`bom`](Self::bom).
    #[must_use]
    pub fn bom(mut self, bom: bool) -> Self {
        self.bom = bom;
        self
    }

    /// Set [`line_ending`](Self::line_ending).
    #[must_use]
    pub fn line_ending(mut self, line_ending: LineEnding) -> Self {
        self.line_ending = line_ending;
        self
    }

    /// Set [`encoding`](Self::encoding).
    #[must_use]
    pub fn encoding(mut self, encoding: Encoding) -> Self {
        self.encoding = encoding;
        self
    }

    /// Set [`guard_formulas`](Self::guard_formulas).
    #[must_use]
    pub fn guard_formulas(mut self, guard_formulas: bool) -> Self {
        self.guard_formulas = guard_formulas;
        self
    }
}

/// Buffered bytes are handed to the writer once they reach this size.
const FLUSH_AT: usize = 64 * 1024;

/// Writes rows as CSV to any [`Write`]. Output is buffered internally.
///
/// Call [`finish`](Self::finish) when done: it flushes the buffer and is where the final write error is
/// reported. Dropping the writer without `finish` still flushes on a best-effort basis, but an error
/// then goes unnoticed.
pub struct CsvWriter<W: Write> {
    /// `None` once `finish` has taken it.
    inner: Option<W>,
    buf: Vec<u8>,
    opts: CsvOptions,
    /// Nothing written yet and no BOM: the first field is checked for the SYLK trap.
    at_start: bool,
    /// An earlier write to `inner` failed, so part of `buf` may already be out: never write it again.
    poisoned: bool,
}

impl<W: Write> CsvWriter<W> {
    /// Start a CSV. Fails with [`Error::Invalid`] if the options are not valid (see
    /// [`CsvOptions::validate`]).
    pub fn new(inner: W, opts: CsvOptions) -> Result<Self> {
        opts.validate()?;
        let mut w = CsvWriter {
            inner: Some(inner),
            buf: Vec::with_capacity(FLUSH_AT + 4096),
            opts,
            at_start: !opts.bom,
            poisoned: false,
        };
        if opts.bom {
            match opts.encoding {
                Encoding::Utf8 => w.buf.extend_from_slice(&[0xEF, 0xBB, 0xBF]),
                Encoding::Utf16Le => w.buf.extend_from_slice(&[0xFF, 0xFE]),
            }
        }
        Ok(w)
    }

    /// Write one row of text fields. No fields writes an empty line.
    pub fn write_row<I, S>(&mut self, fields: I) -> Result<()>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.row(fields, |s: &S| Ok(Cow::Borrowed(s.as_ref())))
    }

    /// Write one row of [`Cell`]s: text as given, numbers as spelled, booleans as `TRUE` or `FALSE`, empty
    /// cells as nothing. No cells writes an empty line.
    pub fn write_cells<'a, I>(&mut self, cells: I) -> Result<()>
    where
        I: IntoIterator<Item = Cell<'a>>,
    {
        self.row(cells, |c: &Cell<'a>| c.as_text())
    }

    fn row<I, F>(&mut self, fields: I, text: F) -> Result<()>
    where
        I: IntoIterator,
        F: Fn(&I::Item) -> Result<Cow<'_, str>>,
    {
        let r = self.row_inner(fields, text);
        if r.is_err() {
            // A row may be half written.
            self.poisoned = true;
        }
        r
    }

    fn row_inner<I, F>(&mut self, fields: I, text: F) -> Result<()>
    where
        I: IntoIterator,
        F: Fn(&I::Item) -> Result<Cow<'_, str>>,
    {
        self.check()?;
        let mut it = fields.into_iter();
        if let Some(first) = it.next() {
            let first = text(&first)?;
            match it.next() {
                None if first.is_empty() => {
                    // A lone empty field would be an empty line, which reads back as no row.
                    self.put_ascii(b'"');
                    self.put_ascii(b'"');
                }
                None => self.write_field(&first)?,
                Some(second) => {
                    self.write_field(&first)?;
                    self.put_ascii(self.opts.delimiter);
                    self.write_field(&text(&second)?)?;
                    for f in it {
                        self.put_ascii(self.opts.delimiter);
                        self.write_field(&text(&f)?)?;
                    }
                }
            }
        }
        self.at_start = false;
        match self.opts.line_ending {
            LineEnding::Crlf => {
                self.put_ascii(b'\r');
                self.put_ascii(b'\n');
            }
            LineEnding::Lf => self.put_ascii(b'\n'),
        }
        if self.buf.len() >= FLUSH_AT {
            self.flush_buf()?;
        }
        Ok(())
    }

    /// Throw away what is buffered instead of writing it. Output already handed over (every 64 KB, and long
    /// fields) stays written. For when the input turns out bad half way and a partial tail is unwanted.
    pub fn abandon(mut self) {
        self.buf.clear();
        self.inner = None;
    }

    /// Hand everything written so far to the underlying writer and flush it.
    pub fn flush(&mut self) -> Result<()> {
        self.check()?;
        self.flush_buf()?;
        match self.inner.as_mut() {
            Some(w) => w.flush().map_err(|e| {
                self.poisoned = true;
                io(e)
            }),
            None => Ok(()),
        }
    }

    fn check(&self) -> Result<()> {
        if self.poisoned {
            Err(Error::Io {
                kind: std::io::ErrorKind::Other,
                message: "An earlier write failed; the CSV writer can't continue".into(),
            })
        } else {
            Ok(())
        }
    }

    /// Flush everything and give back the underlying writer. This is where the final error of a
    /// buffered write shows up.
    pub fn finish(mut self) -> Result<W> {
        self.flush()?;
        self.inner
            .take()
            .ok_or_else(|| invalid("The CSV writer was already finished"))
    }

    fn write_field(&mut self, s: &str) -> Result<()> {
        let delim = self.opts.delimiter;
        let bytes = s.as_bytes();
        let guard = self.opts.guard_formulas;
        let prefix = guard && needs_guard(bytes);
        let sylk = self.at_start && bytes.starts_with(b"ID");
        let quote = sylk
            || bytes
                .iter()
                .any(|&b| special(b, delim) || (guard && matches!(b, b',' | b';' | b'\t')));
        self.at_start = false;
        if quote {
            self.put_ascii(b'"');
        }
        if prefix {
            self.put_ascii(b'\'');
        }
        self.put_body(s, quote)?;
        if quote {
            self.put_ascii(b'"');
        }
        Ok(())
    }

    /// The text of a field, with inner quotes doubled when `quoted`.
    fn put_body(&mut self, s: &str, quoted: bool) -> Result<()> {
        if !quoted {
            return self.put_str(s);
        }
        let mut rest = s;
        while let Some(i) = rest.find('"') {
            let (head, tail) = rest.split_at(i);
            self.put_str(head)?;
            self.put_ascii(b'"');
            self.put_ascii(b'"');
            rest = tail.get(1..).unwrap_or("");
        }
        self.put_str(rest)
    }

    #[inline]
    fn put_ascii(&mut self, b: u8) {
        self.buf.push(b);
        if self.opts.encoding == Encoding::Utf16Le {
            self.buf.push(0);
        }
    }

    fn put_str(&mut self, s: &str) -> Result<()> {
        match self.opts.encoding {
            Encoding::Utf8 => {
                if s.len() >= FLUSH_AT {
                    // Long field: hand it over directly instead of copying it through the buffer.
                    self.flush_buf()?;
                    if let Some(w) = self.inner.as_mut() {
                        if let Err(e) = w.write_all(s.as_bytes()) {
                            self.poisoned = true;
                            return Err(io(e));
                        }
                    }
                } else {
                    self.buf.extend_from_slice(s.as_bytes());
                }
            }
            Encoding::Utf16Le => {
                let mut units = [0u16; 2];
                for c in s.chars() {
                    for u in c.encode_utf16(&mut units).iter() {
                        self.buf.extend_from_slice(&u.to_le_bytes());
                    }
                    if self.buf.len() >= FLUSH_AT {
                        self.flush_buf()?;
                    }
                }
            }
        }
        if self.buf.len() >= FLUSH_AT {
            self.flush_buf()?;
        }
        Ok(())
    }

    fn flush_buf(&mut self) -> Result<()> {
        if !self.buf.is_empty() {
            if let Some(w) = self.inner.as_mut() {
                if let Err(e) = w.write_all(&self.buf) {
                    // Some of the buffer may be out already; writing it again would duplicate data.
                    self.poisoned = true;
                    return Err(io(e));
                }
            }
            self.buf.clear();
        }
        Ok(())
    }
}

impl<W: Write> Drop for CsvWriter<W> {
    /// Best effort: writes what is still buffered, unless an earlier write failed. Errors are lost; use [`CsvWriter::finish`] to see them.
    fn drop(&mut self) {
        if self.inner.is_some() && !self.poisoned {
            let _ = self.flush();
        }
    }
}

#[inline]
fn special(b: u8, delim: u8) -> bool {
    b == delim || b == b'"' || b == b'\r' || b == b'\n'
}

fn io(e: std::io::Error) -> Error {
    Error::Io {
        kind: e.kind(),
        message: e.to_string(),
    }
}

/// Starts like a formula and is not a plain number.
fn needs_guard(b: &[u8]) -> bool {
    matches!(b.first(), Some(b'=' | b'+' | b'-' | b'@' | b'\t' | b'\r')) && !is_plain_number(b)
}

/// `[+-]` then digits with an optional fraction, or a fraction alone, then an optional exponent. No spaces,
/// no thousands separators.
fn is_plain_number(b: &[u8]) -> bool {
    let b = match b.split_first() {
        Some((b'+' | b'-', rest)) => rest,
        _ => b,
    };
    let digits = |s: &[u8]| s.iter().take_while(|c| c.is_ascii_digit()).count();
    let int = digits(b);
    let mut rest = b.get(int..).unwrap_or(&[]);
    let mut frac = 0;
    if let Some((b'.', after)) = rest.split_first() {
        frac = digits(after);
        rest = after.get(frac..).unwrap_or(&[]);
    }
    if int + frac == 0 {
        return false;
    }
    if let Some((b'e' | b'E', after)) = rest.split_first() {
        let after = match after.split_first() {
            Some((b'+' | b'-', r)) => r,
            _ => after,
        };
        let e = digits(after);
        return e > 0 && e == after.len();
    }
    rest.is_empty()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]
    use super::*;

    fn csv(rows: &[&[&str]], opts: CsvOptions) -> Vec<u8> {
        let mut w = CsvWriter::new(Vec::new(), opts).unwrap();
        for r in rows {
            w.write_row(r.iter()).unwrap();
        }
        w.finish().unwrap()
    }

    fn plain() -> CsvOptions {
        CsvOptions {
            bom: false,
            ..CsvOptions::default()
        }
    }

    fn text(rows: &[&[&str]], opts: CsvOptions) -> String {
        String::from_utf8(csv(rows, opts)).unwrap()
    }

    #[test]
    fn quotes_only_when_needed() {
        let s = text(
            &[&["a", "b c", " pad ", "x,y", "q\"q", "l\nl", "c\rc", ""]],
            plain(),
        );
        assert_eq!(s, "a,b c, pad ,\"x,y\",\"q\"\"q\",\"l\nl\",\"c\rc\",\r\n");
    }

    #[test]
    fn empty_rows_and_fields() {
        assert_eq!(
            text(&[&[], &[""], &["", ""], &["a"]], plain()),
            "\r\n\"\"\r\n,\r\na\r\n"
        );
        assert_eq!(text(&[], plain()), "");
    }

    #[test]
    fn bom_and_line_endings() {
        let d = CsvOptions::default();
        assert_eq!(csv(&[&["a"]], d), b"\xEF\xBB\xBFa\r\n");
        let lf = CsvOptions {
            bom: false,
            line_ending: LineEnding::Lf,
            ..d
        };
        assert_eq!(csv(&[&["a", "b"], &["c"]], lf), b"a,b\nc\n");
        // BOM even with no rows.
        assert_eq!(csv(&[], d), b"\xEF\xBB\xBF");
    }

    #[test]
    fn delimiter_is_independent() {
        let o = CsvOptions {
            delimiter: b';',
            ..plain()
        };
        assert_eq!(text(&[&["a,b", "c;d"]], o), "a,b;\"c;d\"\r\n");
        for bad in [b'"', b'\r', b'\n', 0xC3, b'a', b'7', 0x00, 0x1F, 0x7F] {
            let o = CsvOptions {
                delimiter: bad,
                ..plain()
            };
            assert!(CsvWriter::new(Vec::new(), o).is_err());
        }
    }

    #[test]
    fn arabic_bidi_and_astral() {
        let rows: &[&[&str]] = &[
            &["الاسم", "سطر أول\nسطر ثان", "Sara, الرياض (Riyadh) 123"],
            &["😀 emoji", "𝄞 clef", "e\u{301} \u{200F}rlm\u{200E}"],
        ];
        let s = text(rows, plain());
        assert_eq!(
            s,
            "الاسم,\"سطر أول\nسطر ثان\",\"Sara, الرياض (Riyadh) 123\"\r\n😀 emoji,𝄞 clef,e\u{301} \u{200F}rlm\u{200E}\r\n"
        );
    }

    #[test]
    fn utf16le_bytes() {
        let o = CsvOptions {
            encoding: Encoding::Utf16Le,
            delimiter: b'\t',
            ..CsvOptions::default()
        };
        let b = csv(&[&["ع", "a\"b", "😀"]], o);
        let want: Vec<u8> = [
            &[0xFF, 0xFE][..],
            &[0x39, 0x06], // U+0639
            &[0x09, 0x00],
            &[
                0x22, 0x00, b'a', 0, 0x22, 0x00, 0x22, 0x00, b'b', 0, 0x22, 0x00,
            ],
            &[0x09, 0x00],
            &[0x3D, 0xD8, 0x00, 0xDE], // U+1F600
            &[0x0D, 0x00, 0x0A, 0x00],
        ]
        .concat();
        assert_eq!(b, want);
        let no_bom = CsvOptions { bom: false, ..o };
        assert_eq!(csv(&[&["a"]], no_bom), b"a\0\r\0\n\0");
    }

    #[test]
    fn formula_guard() {
        let g = CsvOptions {
            guard_formulas: true,
            ..plain()
        };
        let rows: &[&[&str]] = &[&[
            "=1+1", "+cmd", "-cmd", "@SUM(A1)", "\tx", "-3", "+1.5", "-.5e3", "-", "-3x", "=",
            "ok", "",
        ]];
        assert_eq!(
            text(rows, g),
            "'=1+1,'+cmd,'-cmd,'@SUM(A1),\"'\tx\",-3,+1.5,-.5e3,'-,'-3x,'=,ok,\r\n"
        );
        // A leading CR forces quoting; the prefix goes inside the quotes.
        assert_eq!(text(&[&["\rx"]], g), "\"'\rx\"\r\n");
        // Off by default.
        assert_eq!(text(&[&["=1+1", "-cmd"]], plain()), "=1+1,-cmd\r\n");
    }

    #[test]
    fn guard_quotes_list_separators() {
        let g = plain().guard_formulas(true);
        assert_eq!(
            text(&[&["x;=HYPERLINK(1)", "a,b", "c\td", "plain"]], g),
            "\"x;=HYPERLINK(1)\",\"a,b\",\"c\td\",plain\r\n"
        );
        // With a semicolon delimiter too.
        let g = g.delimiter(b';');
        assert_eq!(text(&[&["a,b", "ok"]], g), "\"a,b\";ok\r\n");
        // Off: no extra quoting.
        assert_eq!(
            text(&[&["x;=1", "a,b"]], plain().delimiter(b'|')),
            "x;=1|a,b\r\n"
        );
    }

    #[test]
    fn guard_rejects_quote_delimiter() {
        assert!(CsvWriter::new(Vec::new(), plain().delimiter(b'\'').guard_formulas(true)).is_err());
        assert_eq!(text(&[&["a", "b"]], plain().delimiter(b'\'')), "a'b\r\n");
    }

    #[test]
    fn drop_without_finish_still_flushes() {
        let mut out = Vec::new();
        {
            let mut w = CsvWriter::new(&mut out, plain()).unwrap();
            w.write_row(["a", "ع"]).unwrap();
        }
        assert_eq!(out, "a,ع\r\n".as_bytes());
        let mut out = Vec::new();
        let mut w = CsvWriter::new(&mut out, plain()).unwrap();
        w.write_row(["x"]).unwrap();
        w.flush().unwrap();
        drop(w);
        assert_eq!(out, b"x\r\n");
    }

    #[test]
    fn sylk_trap_without_bom() {
        assert_eq!(
            text(&[&["ID", "a"], &["ID", "b"]], plain()),
            "\"ID\",a\r\nID,b\r\n"
        );
        assert_eq!(text(&[&["IDENT"]], plain()), "\"IDENT\"\r\n");
        assert_eq!(text(&[&["Id"]], plain()), "Id\r\n");
        assert_eq!(
            csv(&[&["ID"]], CsvOptions::default()),
            b"\xEF\xBB\xBFID\r\n"
        );
    }

    #[test]
    fn builder_setters() {
        let o = CsvOptions::default()
            .delimiter(b'\t')
            .bom(false)
            .line_ending(LineEnding::Lf)
            .encoding(Encoding::Utf16Le)
            .guard_formulas(true);
        assert_eq!(
            (
                o.delimiter,
                o.bom,
                o.line_ending,
                o.encoding,
                o.guard_formulas
            ),
            (b'\t', false, LineEnding::Lf, Encoding::Utf16Le, true)
        );
    }

    #[test]
    fn valid_delimiters() {
        for &ok in b",;\t| :'" {
            assert!(plain().delimiter(ok).validate().is_ok(), "{ok}");
        }
        assert!(plain()
            .delimiter(b'\'')
            .guard_formulas(true)
            .validate()
            .is_err());
    }

    #[test]
    fn cells_are_formatted_by_kind() {
        let row = [
            Cell::Text("a,b"),
            Cell::Number("1250.50"),
            Cell::Number("-3"),
            Cell::Bool(true),
            Cell::Bool(false),
            Cell::Empty,
        ];
        let mut w = CsvWriter::new(Vec::new(), plain().guard_formulas(true)).unwrap();
        w.write_cells(row).unwrap();
        w.write_cells([Cell::Empty]).unwrap();
        w.write_cells([]).unwrap();
        assert_eq!(
            String::from_utf8(w.finish().unwrap()).unwrap(),
            "\"a,b\",1250.50,-3,TRUE,FALSE,\r\n\"\"\r\n\r\n"
        );
    }

    #[test]
    fn abandon_drops_the_buffer() {
        let mut out = Vec::new();
        let mut w = CsvWriter::new(&mut out, plain()).unwrap();
        w.write_row(["a"]).unwrap();
        w.abandon();
        assert!(out.is_empty());
    }

    #[test]
    fn io_error_keeps_its_kind() {
        struct Pipe;
        impl Write for Pipe {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut w = CsvWriter::new(Pipe, plain()).unwrap();
        w.write_row(["a"]).unwrap();
        assert!(matches!(
            w.finish(),
            Err(Error::Io {
                kind: std::io::ErrorKind::BrokenPipe,
                ..
            })
        ));
    }

    #[test]
    fn plain_numbers() {
        for ok in ["1", "-3", "+3", "1.", ".5", "-1.5e10", "2E-3"] {
            assert!(is_plain_number(ok.as_bytes()), "{ok}");
        }
        for bad in ["", "-", ".", "e5", "1e", "1e+", "1,5", "1 ", "0x1", "--1"] {
            assert!(!is_plain_number(bad.as_bytes()), "{bad}");
        }
    }

    #[test]
    fn long_field_and_many_rows() {
        let long = "ع".repeat(300_000);
        let mut w = CsvWriter::new(Vec::new(), plain()).unwrap();
        w.write_row([long.as_str(), "x"]).unwrap();
        let out = w.finish().unwrap();
        assert_eq!(out.len(), long.len() + 4);
        let quoted = format!("{long}\"");
        let mut w = CsvWriter::new(Vec::new(), plain()).unwrap();
        w.write_row([quoted.as_str()]).unwrap();
        assert_eq!(w.finish().unwrap().len(), quoted.len() + 5);
        let mut w = CsvWriter::new(Vec::new(), plain()).unwrap();
        for i in 0..200_000 {
            w.write_row([i.to_string(), "مرحبا".into()]).unwrap();
        }
        let out = String::from_utf8(w.finish().unwrap()).unwrap();
        assert_eq!(out.lines().count(), 200_000);
        assert!(out.ends_with("199999,مرحبا\r\n"));
    }

    #[test]
    fn utf16_long_field_flushes() {
        let o = CsvOptions {
            encoding: Encoding::Utf16Le,
            bom: false,
            ..CsvOptions::default()
        };
        let long = "a😀".repeat(100_000);
        let mut w = CsvWriter::new(Vec::new(), o).unwrap();
        w.write_row([long.as_str()]).unwrap();
        assert_eq!(w.finish().unwrap().len(), 100_000 * 6 + 4);
    }

    struct Failing;
    impl Write for Failing {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk full"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Accepts `limit` bytes in total, then fails (a short write first, like a full disk).
    struct Limited {
        got: Vec<u8>,
        limit: usize,
    }
    impl Write for Limited {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let room = self.limit - self.got.len();
            if room == 0 {
                return Err(std::io::Error::other("full"));
            }
            let n = room.min(b.len());
            self.got.extend_from_slice(&b[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn failed_write_poisons_and_drop_does_not_duplicate() {
        let mut sink = Limited {
            got: Vec::new(),
            limit: 5,
        };
        {
            let mut w = CsvWriter::new(&mut sink, plain()).unwrap();
            w.write_row(["abcdefgh", "ijk"]).unwrap();
            assert!(w.flush().is_err());
            assert!(w.write_row(["x"]).is_err());
            assert!(w.flush().is_err());
        }
        // Exactly the first 5 bytes, nothing written twice.
        assert_eq!(sink.got, b"abcde");
        // Dropped straight after a failed flush: same.
        let mut sink = Limited {
            got: Vec::new(),
            limit: 3,
        };
        let mut w = CsvWriter::new(&mut sink, plain()).unwrap();
        w.write_row(["abcdefgh"]).unwrap();
        assert!(w.flush().is_err());
        drop(w);
        assert_eq!(sink.got, b"abc");
    }

    #[test]
    fn io_errors_surface() {
        let mut w = CsvWriter::new(Failing, plain()).unwrap();
        w.write_row(["a"]).unwrap();
        assert!(
            matches!(w.finish(), Err(Error::Io { message, .. }) if message.contains("disk full"))
        );
    }
}
