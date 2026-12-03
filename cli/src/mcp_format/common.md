# write_office_file: content format

Call write_office_file with `path`, `content` (a JSON object, the format below) and optionally `kind`, `overwrite` and `options`. All text is Unicode: write Arabic, Hebrew and other scripts as themselves, not as escapes.

Rules for every kind:
- `content` is an object. Keys the writer does not know are errors, and the error lists the valid keys.
- Paths: relative to the allowed folder, or absolute inside it. The folder must exist; the extension must match the kind exactly (.csv, .tsv, .xlsx, .docx); names starting with a dot are refused. An existing file is replaced only with `overwrite: true`.
- Choosing the kind: csv for plain tables that other programs read; xlsx for anything Excel users will open: Arabic or other non-Latin text without encoding trouble, leading zeros (00123), long digit strings such as IBANs or phone numbers, dates, number formats, formulas, several sheets, styles. docx for documents.
- Every call returns a read-back made by Fetlar's reader; check it against what you meant to write.
