# Benchmark methodology: Fetlar 0.7.0, run on 2026-12-04

Fetlar 0.7.0 was measured on 2026-12-04. The other three tools were measured on 2026-12-03 with the same files, method
and machine, and their numbers are carried over (their accuracy was re-scored on 2026-12-04 and did not change).

## What was tested

- **Files:** 112 real Office files, unmodified: 46 Word, 36 Excel and 30 PowerPoint. 18 are in Arabic (the
  reference text is more than 30% Arabic letters). File names show they come from statistics offices,
  central banks, governments, universities and companies.
- **Tools and versions:** Fetlar 0.7.0, Docling 2.154.0 for speed (2.156.0 for the 2026-12-04 accuracy re-score), MarkItDown 0.1.9 (`[all]`, plugins off) and
  pandoc 3.13 (`-f <format> -t gfm --wrap=none`). Python tools were run with `uv`.
- **lxml pin:** with unpinned dependencies, lxml 6.2.0 breaks the Word reader MarkItDown uses (mammoth 1.13.0):
  46 of the 112 files failed with "Could not find the body element". MarkItDown and Docling were run with
  lxml 6.1.3. A fresh install of MarkItDown could hit that breakage.
- **Machine:** MacBook Pro (Mac17,2), Apple M5 10-core, 24 GB, macOS 27.3. This was not an idle machine:
  other processes were running throughout (load average about 2.5 to 3.5). A re-run on a quiet machine is
  planned.

## Accuracy

- **Reference:** each file saved as PDF by LibreOffice (`soffice --headless --convert-to pdf`), then
  `pdftotext`, for all 112 files. LibreOffice also rendered the workbook with more than 2 million cells
  that crashed Excel in the earlier run, so 112 files are scored (111 before).
- **Score:** unique-word agreement between a tool's output and the reference text (NFKC, case-folded,
  Arabic diacritics and tatweel removed). **Recall** is the share of the reference words the tool found;
  **precision** is the share of the tool's words that are in the reference. Each number is the mean over
  the files that tool converted.
- **Failures:** Fetlar 0, MarkItDown 0, Docling 4, pandoc 1. A failed file is excluded from that tool's
  mean, which flatters the tool. With failures counted as 0, the all-files figures are Docling 84.5 / 83.5
  and pandoc 85.9 / 80.4 (Fetlar and MarkItDown do not change).
- **Not comparable with earlier numbers:** the previous published run used Microsoft Office's PDFs for
  everything except the Arabic files. Those PDFs no longer exist, so this run uses LibreOffice for all
  files. The like-for-like change (LibreOffice reference both times) is Fetlar 94.4 / 92.7 to 94.5 / 92.8.
  The 0.5.0 numbers do not show an accuracy change, and 0.6.0 scores the same: 94.5 / 92.8 on all files,
  with Word recall 92.0 (0.5.0: 92.1) and PowerPoint recall 93.6 (0.5.0: 93.7). The other three tools score
  exactly as in the 0.5.0 run.
- **0.7.0 against 0.6.0:** 94.5 / 92.7 on all files (0.6.0: 94.5 / 92.8). The 0.1-point precision drop comes
  from the new caption line before each chart (`Chart (column): …`), whose words are not in the PDF text.
  PowerPoint is 93.7 / 85.2 (0.6.0: 93.6 / 85.3). Reading diagrams changes the order of words, which this
  score does not measure.
- **Not blind any more:** the set was tested blind once (2026-11-23), then inspected while Fetlar was
  developed. Accuracy on it is no longer a blind result. Speed and memory are not affected.
- **What the score is:** agreement with the text layer of a PDF, not truth. LibreOffice shows equation text
  boxes as pictures and prints no speaker notes, so PowerPoint scores lower for tools that read them.
  Fetlar reads speaker notes by default, which counts against its PowerPoint precision. On PowerPoint,
  Fetlar does not lead: Docling has higher precision (99.7%) and MarkItDown higher recall (95.0%).
- **PowerPoint with speaker notes (new in this run):** because the slide PDF has no notes, each deck was also
  saved by LibreOffice with its notes pages (`impress_pdf_Export` with `ExportNotesPages`), and the 30 decks
  were scored against that text. Recall / precision: Fetlar 93.3 / 94.3, MarkItDown 94.4 / 98.3, Docling
  83.0 / 99.7 (1 deck failed), pandoc 82.2 / 87.1. MarkItDown leads on PowerPoint here. Most of what Fetlar
  misses is slide footer text and slide numbers, which it leaves out by default (`--slide-numbers` adds the
  numbers); most of its extra words are equations, which it writes as text and the PDF draws as pictures.
- **Arabic:** on the 18 Arabic files, recall / precision is Fetlar 82.3 / 86.5, Docling 78.9 / 83.3,
  MarkItDown 78.3 / 83.2, pandoc 77.9 / 83.2. On the other 94 files: 96.9 / 94.0, 89.4 / 87.3,
  90.1 / 81.6, 88.4 / 80.7. The Arabic reference text has a known lam-alef ordering problem.

## Speed and memory

Every tool ran alone, one after another, on all 112 files.

- **Fetlar and pandoc:** a new process per file; wall time from spawn to exit (includes process start-up,
  output discarded). Fetlar ran 3 times; the published figures are the median of the 3 runs (run medians 5.4 to
  5.7 ms, totals 1.94 to 2.03 s, peak 0.240 to 0.265 GB; 1-minute load average about 4 when it started).
  Fetlar 0.6.0 on 2026-12-03: 6.0 ms, 2.0 s, 0.456 GB. On 2026-12-03 a separate check of pandoc right after the main run gave 62.6 ms median and 130.4 s total.
- **MarkItDown and Docling:** one warm Python process for all files, in-process time per conversion, imports
  excluded. This favours them: start-up took 1.6 s for Docling (29.0 s the first time it ran on this Mac)
  and 0.6 s for MarkItDown. Both were pinned (`markitdown[all]==0.1.9`, `docling==2.154.0`, `lxml==6.1.3`)
  in a fresh environment.
- **Peak memory:** peak resident memory of the process, which is the largest workbook (more than 2 million
  cells) for every tool. Fetlar reads that workbook on all cores.

| Tool | Median per file | All 112 files | Peak memory |
|---|---|---|---|
| Fetlar | 5.4 ms | 2.0 s | 0.265 GB |
| pandoc | 63.1 ms | 124.5 s | 10.265 GB |
| MarkItDown | 79.8 ms | 218.6 s | 1.817 GB |
| Docling | 180.2 ms | 341.0 s | 7.350 GB |

Compared with the 0.5.0 run (2026-11-29, a busier machine: load 3 to 12), pandoc and MarkItDown were faster,
Docling was slower per file and faster in total, and Fetlar's total went from 2.3 s to 2.0 s.
Docling's total adds up the 108 files it converted (4 failed); the other totals cover all 112 files.

## Results files

[`results.json`](results.json) holds the numbers the charts are drawn from.
