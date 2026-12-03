# Benchmark methodology: Fetlar 0.5.0, run on 2026-11-29

## What was tested

- **Files:** 112 real Office files, unmodified: 46 Word, 36 Excel and 30 PowerPoint. 18 are in Arabic (the
  reference text is more than 30% Arabic letters). File names show they come from statistics offices,
  central banks, governments, universities and companies.
- **Tools and versions:** Fetlar 0.5.0, Docling 2.154.0, MarkItDown 0.1.9 (`[all]`, plugins off) and
  pandoc 3.13 (`-f <format> -t gfm --wrap=none`). Python tools were run with `uv`.
- **lxml pin:** with unpinned dependencies, lxml 6.2.0 breaks the Word reader MarkItDown uses (mammoth 1.13.0):
  46 of the 112 files failed with "Could not find the body element". MarkItDown and Docling were run with
  lxml 6.1.3. A fresh install of MarkItDown could hit that breakage.
- **Machine:** MacBook Pro (Mac17,2), Apple M5 10-core, 24 GB, macOS 27.3. This was not an idle machine:
  other processes were running throughout (load average 3 to 12). A re-run on a quiet machine is planned.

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
  The 0.5.0 numbers do not show an accuracy change.
- **Not blind any more:** the set was tested blind once (2026-11-23), then inspected while Fetlar was
  developed. Accuracy on it is no longer a blind result. Speed and memory are not affected.
- **What the score is:** agreement with the text layer of a PDF, not truth. LibreOffice shows equation text
  boxes as pictures and prints no speaker notes, so PowerPoint scores lower for tools that read them.
  Fetlar reads speaker notes by default, which counts against its PowerPoint precision. On PowerPoint,
  Fetlar does not lead: Docling has higher precision (99.7%) and MarkItDown higher recall (95.0%).
- **Arabic:** on the 18 Arabic files, recall / precision is Fetlar 82.3 / 86.5, Docling 78.9 / 83.3,
  MarkItDown 78.3 / 83.2, pandoc 77.9 / 83.2. On the other 94 files: 96.9 / 94.0, 89.4 / 87.3,
  90.1 / 81.6, 88.4 / 80.7. The Arabic reference text has a known lam-alef ordering problem.

## Speed and memory

Every tool ran alone, one after another, on all 112 files.

- **Fetlar and pandoc:** a new process per file; wall time from spawn to exit (includes process start-up,
  output discarded). Fetlar ran 6 times; the published figures are the per-file median of the first 3 runs
  (run medians 5.7 to 6.5 ms, totals 2.1 to 2.5 s).
- **MarkItDown and Docling:** one warm Python process for all files, in-process time per conversion, imports
  excluded. This favours them: Docling's first import takes 29.0 s (444 s for the whole process including
  imports), MarkItDown's 0.3 s.
- **Peak memory:** peak resident memory of the process, which is the largest workbook (more than 2 million
  cells) for every tool. Fetlar reads that workbook on all cores.

| Tool | Median per file | All 112 files | Peak memory |
|---|---|---|---|
| Fetlar | 6.0 ms | 2.3 s | 0.447 GB |
| pandoc | 88.4 ms | 157.3 s | 9.789 GB |
| MarkItDown | 83.8 ms | 232.2 s | 1.854 GB |
| Docling | 162.9 ms | 386.2 s | 7.215 GB |

Every tool was slower than in the previous run on the same files, which fits a busy machine.

## Results files

[`results.json`](results.json) holds the numbers the charts are drawn from.
