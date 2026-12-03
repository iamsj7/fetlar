## docx

Most used keys (all described below):
- Table look: `"borders": true` (or a style name or object), `"widths": [2, 1, 1]` (inches) or `"auto"`, `"header_rows": 1`, `"header_shading": "D9E2F3"`, `"band_shading": "F2F2F2"`, `"cell_align": {"1,1": "center"}`.
- Merged cells: `"merges": [{"from": [0, 0], "to": [0, 2], "text": "Title"}]` (row, column, counted from 0), or one cell as `{"text": "...", "span": 2}`.
- Numbered headings: top-level `"heading_numbers": "1.1"`; a table of contents: `{"type": "toc", "levels": "1-3"}`.
- Pictures: `{"type": "image", "src": "data:image/png;base64,...", "width_in": 3, "alt": "..."}` (a data URI or a file path; URLs are not fetched).
- Page and look: `"sections": [{"page": "A4", "orientation": "landscape", "margins": {...}}]`, `"headers"`, `"footers"` (with `{"field": "PAGE"}`), `"watermark": "DRAFT"`, `"styles"`, `"defaults"`.
- Callout box: `{"type": "text_box", "width_in": 4, "shading": "FFF2CC", "blocks": [...]}`.

```json
{
  "kind": "docx",
  "rtl": true,
  "properties": {"title": "خطة الطوارئ", "author": "الأمن والسلامة", "language": "ar-SA"},
  "footers": {"default": [{"text": "صفحة "}, {"field": "PAGE"}, {"text": " من "}, {"field": "NUMPAGES"}]},
  "blocks": [
    {"type": "heading", "level": 1, "text": "خطة الطوارئ"},
    {"type": "paragraph", "text": "تهدف هذه الخطة إلى حماية الموظفين والزوار في حالات الطوارئ."},
    {"type": "list_item", "ordered": true, "level": 0, "text": "إخلاء المبنى فوراً"},
    {"type": "list_item", "ordered": true, "level": 0, "text": "التوجه إلى نقطة التجمع"},
    {"type": "table", "header_rows": 1, "rows": [["المسؤول", "الهاتف"], ["مدير الأمن", "0112345678"]]}
  ]
}
```

Top level: `blocks` (or `sections`, below), `rtl` (true: every section, paragraph and table is right to left; set it for Arabic and Hebrew documents, which also selects Arabic as the complex-script language, and leaves the main language alone; set `defaults.bidi_lang` for Hebrew; a paragraph that is English only should get `"rtl": false` if it should read left to right), `properties` (`title`, `author`, `subject`, `keywords`, `comments`, `category`, `company`, `language`, `created`, `custom`), `defaults` (`font`, `cs_font`, `size` in points, `lang`, `bidi_lang`, `space_after`, `line_spacing`), `styles`, `lists`, `headers`, `footers`, `heading_numbers`, `watermark`, `embed_fonts` (list of .ttf files, as paths inside the allowed folder or base64 data: URIs, embedded in the file so brand fonts show on machines without them; TrueType only, not .otf with CFF outlines or .ttc; fonts whose license forbids embedding are refused; a font named but neither embedded nor installed here is a warning in the reply).

Blocks (each has `type`):
- `heading` (`level` 1 to 9, `text`), `paragraph` (`text`, or `runs`), `list_item` (`text` or `runs`; `ordered` true or false, `level` 0 to 8, `num_format` such as decimal, lowerLetter, upperRoman, arabicAlpha, arabicAbjad, hindiNumbers, or a name from `lists`; `list`: a number to start a new list; `start`: the number an ordered list begins at, on its first item). A heading takes `level`, `numbered` (false: leave this heading out of `heading_numbers`) and the paragraph keys; `ordered`, `num_format` and `list` on a heading or paragraph exit 3, and so does `level` on a paragraph (headings are numbered by `heading_numbers`).
- `table`: `rows` (a list of rows; a cell is TEXT, never a number: write "42"), `header_rows`, `repeat_header`, `header_shading` (RRGGBB), `borders` (true, a border style name, or a border object, below), `widths` (inches per column, or "auto": sized to the text within the page width), `header_color` (RRGGBB text of header rows), `header_bold` (default true for header rows), `band_shading` (RRGGBB for every second body row, or [odd, even]), `cell_padding` (points, or {top, bottom, left, right}), `font_size` (points for all cell text; a cell's own settings win over the table's), `merges` (`[{"from": [row, col], "to": [row, col], "text": "..."}]`, counted from 0), `cell_align` (`{"1,1": "center"}`), `rtl`, `style`, `align`, `width_pct`, `caption`, `row_height`. A cell can be an object: `{"text": "...", "span": 2, "shading": "D9E2F3", "valign": "center", "bold": true, "color": "C00000"}` or `{"blocks": [...]}` for nested content. A cell object takes exactly: `text` or `runs` (not both), `blocks`, `span` (columns), `shading` (RRGGBB), `valign` (top, center, bottom), `width` (inches), `no_wrap`, every paragraph key below (`align`, `rtl`, `border`, `tabs`, ...) and every run key below (`bold`, `italic`, `color`, `size`, `font`, ...; given on the cell they apply to its text). Any other key exits with code 3.
- `image`: `src` as a data URI (`"data:image/png;base64,iVBOR..."`) or a path inside the allowed folder; PNG, JPEG, GIF or BMP only (SVG is refused), at most 100 megapixels, at most 1,000 different pictures; `width_in`, `height_in`, `alt` (always give alt text), `name`. A URL is refused (nothing is downloaded): save the file and give its path, or use a data URI.
- `toc` (`levels`: "1-3"; lists the headings, Word updates page numbers on opening), `page_break`.
- `text_box`: a framed box holding `blocks` (or `text`/`runs` for one paragraph): `width_in` (default 3), `height_in` (default: grows to fit), `border` (true, false, "RRGGBB" or `{"color", "width"}` in points), `shading` (RRGGBB), `align` (left, center, right: where it sits), `float` ("left" or "right": text wraps around it), `padding_in`, `name`. The text above and below stops at the box. No text box inside a text box, none in notes. Fetlar reads its text back as ordinary blocks.

Paragraph keys (also on headings and list items): `style` (a built-in such as Title, Subtitle, Quote, or one from `styles`), `align` (left, center, right, justify), `rtl`, `space_before`, `space_after` (points), `line_spacing` (1.5 is one and a half lines), `indent_left`, `indent_right`, `indent_first`, `indent_hanging` (inches), `keep_with_next`, `keep_together`, `page_break_before`, `outline_level`, `border`, `shading`, `tabs`, `bookmark`, and also `line_exact`, `line_at_least`, `widow_control`, `contextual_spacing`, `suppress_line_numbers`. A border (`border` on a paragraph, `borders` on a table) is `true`, a style name (single, double, dotted, dashed, thick, ...), or an object `{"style": "single", "width": 0.5, "color": "RRGGBB", "space": 4}`: `style` (default single), `width` in points (default 0.5), `color` (RRGGBB or auto) and `space` in points; no other keys. A paragraph `border` can also be per side: `{"bottom": {...}, "top": true}` with `top`, `bottom`, `left`, `right`, `between` (`start`/`end` are aliases of left/right, which Word mirrors in right-to-left text); it works in headers and footers too, e.g. a rule under a header. `tabs` is a list of tab stops `{"pos": 3, "kind": "right", "leader": "dot"}`: `pos` (inches, required), `kind` (left, center, right, decimal, bar, clear, start, end; default left) and `leader` (none, dot, hyphen, underscore, heavy, middleDot); the key is `kind`, not `align`, and no other keys are accepted. Run keys, usable in `runs` items or directly on a block for all its text: `bold`, `italic`, `underline`, `strike`, `color` (RRGGBB), `highlight` (yellow, ...), `size` (points), `font`, `cs_font` (the Arabic font), `superscript`, `subscript`, `small_caps`, `all_caps`, `hidden`, `spacing`, `shading`, `lang`, `rtl`, `style` (a character style), and also `underline_color`, `double_strike`, `east_asia_font`, `bold_cs`, `italic_cs`, `size_cs`, `no_proof`.

Runs (`"runs": [...]`; an item can also be plain text): each is `{"text": "...", ...run keys}` plus, optionally, one or more of: `link` (`https://...`, `mailto:...` or `#bookmark`; `tooltip`), `footnote` or `endnote` (the note text), `comment` (`comment_author`, `comment_initials`), `bookmark`, `tab`: true, `break`, `symbol`. `field` (PAGE, NUMPAGES, SECTIONPAGES, DATE, TIME, SEQ, REF, PAGEREF, TOC, ...; fields that run programs or fetch files are refused; settings `result`, `name`, `format`, `instruction`) is a run of its own: it takes no `symbol`, `tab` or `break`, and `result` (or `text`, the same thing) is the text it shows until Word updates it. Order inside one run: the `text` comes first, then the `symbol` (a character code such as 169; `symbol_font`, default Symbol), then the `tab`, then the `break`. So `{"text": "FIRST", "break": "line"}` writes FIRST and then a line break, and `{"text": "Name", "tab": true}` writes Name and then a tab. `break` is `line` (a new line in the same paragraph), `page` (the next page) or `column` (the next column). A key that would be ignored (a field next to a break, `result` without `field`, `tooltip` without `link`) exits with code 3 instead of being dropped.

Mixed Arabic and English in one paragraph: keep `rtl` on the paragraph and put the English words in their own runs (`{"text": "Q3 report", "lang": "en-US"}`); the order shown is handled by Word's bidi algorithm.

Headers and footers: `"headers": {"default": "Annual report", "first": "Cover", "even": "..."}`; each value is text, a runs list, or `{"blocks": [...]}`. A `first` entry gives the first page its own header or footer.

Styles: `"styles": [{"id": "Note", "name": "Note", "type": "paragraph", "based_on": "Normal", "font": "Georgia", "size": 11, "color": "555555", "italic": true, "space_after": 8}]`, then `"style": "Note"` on a paragraph. Types: paragraph, character, table.

Heading numbers: top-level `"heading_numbers"`: `true` or "1.1" (1, 1.1, 1.1.1), "1.1.", "chapter" (Chapter 1, then 1.1), "A." (A., A.1), "I." (I., I.1), "I.A.1" (outline), "arabic-indic" (digits ١.١), "abjad" (أ., then أ.١); or `{"style": "1.1", "start": 1, "levels": 3, "suffix": "tab"|"space"|"nothing"}`. Real Word multilevel numbering linked to Heading 1 to 9: new headings added in Word number themselves, the table of contents lists the numbers, and Fetlar reads them back ("1.2 Scope"). `"numbered": false` on a heading leaves it out (Abstract); headings inside table cells, text boxes and headers are never numbered.

Watermark: top-level `"watermark": "DRAFT"` or `{"text": "CONFIDENTIAL", "color": "C0C0C0", "opacity": 0.5, "font": "Calibri", "diagonal": true}`: light grey diagonal text behind the page text, in every header of every section (a section can set its own `"watermark"`, or false for none). It shows in Word and LibreOffice; it is not text Fetlar reads back.

Lists: `"lists": {"legal": {"legal": true}}` defines a named multilevel list (1, 1.1, 1.1.1) used with `"num_format": "legal"`.

Sections (page setup): instead of `blocks`, `"sections": [{"page": "A4", "orientation": "landscape", "margins": {"top": 1, "bottom": 1, "left": 1.25, "right": 1.25}, "columns": 2, "start": "next_page", "rtl": true, "headers": {...}, "footers": {...}, "blocks": [...]}]`.

Markdown instead of JSON: pass `markdown` (a string) to write_office_file instead of `content`, and optionally `style` (an object with `defaults`, `styles`, `lists`, `headers`, `footers`, `properties`, `rtl`, `embed_fonts` (paths inside the allowed folder), `heading_numbers`, `watermark`, one `sections` entry holding only the page setup, and `table` for the styling of every table (`header_shading`, `header_color`, `header_bold`, `font_size`, `widths`, `band_shading`, ...; never `rows`, `merges` or `caption`); no `blocks`). Supported: headings (# and underlined), paragraphs, hard line breaks (two spaces or a backslash), bold, italic, strikethrough, inline code, fenced code blocks, links (only http, https and mailto stay links), pictures (same rules as `image`), ordered lists (the start number is kept) and bullet lists with nesting, `- [ ]` and `- [x]` task items, quotes (Quote style), `---` rules, footnotes (`[^1]` and `[^1]: text`: real Word footnotes; the note keeps its text only), pipe tables with a header row and `:---:` alignment (columns are sized to their text unless the style's `table` sets `widths`), HTML tables (`<table>` with `<tr>`, `<td>`, `<th>`, `colspan`, `rowspan`, `<caption>`, bold, italic, code, links and `<br>` in cells), heading ids (`## Results {#results}`; every heading also has GitHub's id from its text, e.g. `#methods-and-data`) with internal links `[see](#results)` (bookmarks and links inside the file), backslash escapes and HTML entities. Whatever cannot be kept is never dropped silently: a warning says what (on stderr, or `Warnings` in the reply), for example a picture given by URL (not fetched; its alt text stays), a picture in a table cell, a table inside a table cell, a link to a file or an unknown id, a raw HTML tag other than `<br>` and comments (its text stays), a footnote without a definition. A front matter block of `key: value` lines (`title`, `author`, `subject`, `keywords`, `language`) sets the properties. `rtl` is set when most of the text is Arabic or Hebrew; a paragraph or table in the other direction gets its own `rtl`. A paragraph style with id `Code` in `styles` restyles code blocks.

Safe mode is always on: links must be http, https, mailto or `#bookmark`, and only fields that compute from the document are allowed.

Example with styles, a header, a footnote, a link, a merged table and a picture (a 1x1 PNG):

```json
{
  "kind": "docx",
  "styles": [{"id": "Note", "name": "Note", "type": "paragraph", "based_on": "Normal", "italic": true, "color": "555555"}],
  "headers": {"default": "Quarterly report"},
  "footers": {"default": [{"text": "Page "}, {"field": "PAGE"}]},
  "blocks": [
    {"type": "heading", "level": 1, "text": "Summary"},
    {"type": "paragraph", "runs": [{"text": "Revenue grew "}, {"text": "12%", "bold": true}, {"text": " (see the ", "footnote": "Source: finance, 2026."}, {"text": "dashboard", "link": "https://example.com/dash"}, {"text": ")."}]},
    {"type": "paragraph", "style": "Note", "text": "Figures are unaudited."},
    {"type": "table", "header_rows": 1, "header_shading": "D9E2F3", "borders": true, "widths": [2, 1, 1], "rows": [["Region", "Q1", "Q2"], ["North", "10", "12"], ["Total", "10", "12"]], "merges": [{"from": [2, 1], "to": [2, 2], "text": "22"}]},
    {"type": "image", "src": "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/q842iQAAAABJRU5ErkJggg==", "width_in": 1, "alt": "A single pixel"}
  ]
}
```
