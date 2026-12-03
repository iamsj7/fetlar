# DOCX writer: templates and an MCP tool (design, not built yet)

The writer builds a document from nothing. Two uses need more: filling an existing template, and exposing the
writer to a model through an MCP tool. This note records what each needs, so the writer does not grow in a way
that blocks them.

## Starting from a template

A template is a .docx whose styles, numbering, headers, footers, page setup and theme stay, and whose body is
replaced. The writer would read the template once (the reader's zip and XML code can be reused) and seed its
state from it before the first body byte:

| State | Today | Seeded from a template |
|---|---|---|
| Style ids and names (`styles`, `styles_used`, `check_styles`) | built-ins plus `add_style` | every `w:style` of the template's `styles.xml`: id, name, kind, `basedOn`, `link`, `next`. The template's styles replace the built-ins in `merged_styles`; the writer's checks (kinds, cycles, names) then apply to them. The template's `styles.xml` is copied through unchanged, not regenerated |
| Numbering (`lists`, `nums`) | `add_list` builds `abstractNum` and `num` | `numbering.xml` copied through; `ListId` and `ListInstance` would be built from its `abstractNumId` and `numId` values, and new ones continue after the largest id in it |
| Relationship ids | `rId1..6` fixed, `rId100+` headers and footers, `rId1000+` body | read the template's `document.xml.rels`; keep its ids; start the body counter above the largest one |
| Part names and content types | fixed (`word/header1.xml`, `word/media/image1.png`) | continue the template's numbering (`header3.xml` if it has two); keep its `[Content_Types].xml` overrides and add ours |
| Bookmark ids and names (`Names`), drawing ids (`ids`) | counters from 1 | start above the template's largest `w:id` and `docPr id`; `Names` is pre-filled with the template's bookmark names |
| Section properties | `SectionProps` | the template's last `sectPr` is the starting `SectionProps` (header and footer references included) |
| Document defaults, theme, settings, `docProps` | generated | copied; settings merged (`evenAndOddHeaders`, `updateFields` stay under writer control) |

What stays hard: a template's body content controls and merge fields (a replace-in-place operation, not the
streaming body this writer is built around), and macros (`.dotm`) which are refused. The streaming design
holds: only the seed above is read up front; the body still streams.

The ids in the types are the seams. `ListInstance` and `HeaderFooterId` are opaque on purpose, so their
numbering can change without breaking callers; `ParaFormat::numbering` takes the typed id for the same reason.

## What an MCP tool must restrict

`DocxOptions::safe()` is the library's part; the tool owns the rest. A tool that builds documents from what a
model or a user sent gets hostile input by default (prompt injection reaches the arguments).

Done in the library by `safe` mode:

- Field instructions are an allow-list: `PAGE`, `NUMPAGES`, `SECTIONPAGES`, `SECTION`, `DATE`, `TIME`,
  `CREATEDATE`, `SAVEDATE`, `SEQ`, `REF`, `PAGEREF`, `NOTEREF`, `STYLEREF`, `TOC`, `HYPERLINK`, `TITLE`,
  `AUTHOR`, `SUBJECT`, `KEYWORDS`, `NUMWORDS`, `NUMCHARS`. Everything else is refused, notably `DDE`, `DDEAUTO`
  (run a program), `INCLUDEPICTURE` and `INCLUDETEXT` (read a file or URL when the field updates), `LINK`,
  `IMPORT`, `MACROBUTTON`, `DATABASE`, `IF`/`QUOTE` (can nest the others).
- Links (`Link::external`, `HYPERLINK` fields) must start with `http://`, `https://` or `mailto:`. No `file:`,
  `javascript:`, `data:`, UNC paths (`\\server\share`, which leak NTLM hashes when opened) or relative paths.
- `update_fields_on_open` is refused (it makes Word ask its reader to run field updates).

Left to the tool (the library takes bytes and strings, so it never opens a path itself; `fetlar write` does):

- Pictures: take bytes the tool fetched, or paths only inside one folder, resolved with `canonicalize` and
  checked to stay under it (no `..`, no symlinks out, no absolute paths, no `file:`/`http:` sources). The CLI
  `image` block resolves any path next to the input today and is not for untrusted input.
- Input size: cap the JSON or the call arguments (a few MB), the number of blocks, nesting depth of tables
  (the library allows deep nesting; Word copes badly with hundreds of levels), picture bytes in total
  (pictures stay in memory until `finish`), and the output size (stop the writer, discard the sink).
- Time: run the writer on a blocking thread with a deadline, and `abandon()` it when the deadline passes.
- Output location: return the bytes or write under a folder the tool owns, with a name it chose.
- Properties: `DocProperties` text is written as given (author, company); do not let input name a real person
  as author unless the user said so.
- Content, not format: the writer cannot know whether text is harmful; it only keeps the file from carrying
  active content.
