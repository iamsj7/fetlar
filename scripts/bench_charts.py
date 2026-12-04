"""Draw the benchmark charts in docs/bench from docs/bench/results.json.

    uv run scripts/bench_charts.py

Writes accuracy-light.svg, accuracy-dark.svg, speed-light.svg and speed-dark.svg. The README shows the
light or dark file to match the reader's theme. No dependencies: plain SVG.
"""

import json
from html import escape
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent / "docs" / "bench"

THEMES = {
    "light": {"surface": "#F7F9F8", "ink": "#0D1717", "ink2": "#455958", "muted": "#586B6A",
              "us": "#236664", "them": "#B8C4C3", "rule": "#DCE4E3"},
    "dark": {"surface": "#090D0D", "ink": "#ECF2F2", "ink2": "#94A8A8", "muted": "#7D9494",
             "us": "#40A3A0", "them": "#587272", "rule": "#1F2E2E"},
}
FONT = "-apple-system, BlinkMacSystemFont, 'Segoe UI', Helvetica, Arial, sans-serif"


def bar(x, y, w, h, fill, r=4):
    """A bar anchored to the baseline: rounded top corners only."""
    if h <= 0:
        return ""
    r = min(r, w / 2, h)
    return (f'<path d="M{x:.1f},{y + h:.1f} V{y + r:.1f} Q{x:.1f},{y:.1f} {x + r:.1f},{y:.1f} '
            f'H{x + w - r:.1f} Q{x + w:.1f},{y:.1f} {x + w:.1f},{y + r:.1f} V{y + h:.1f} Z" fill="{fill}"/>')


def text(x, y, s, size, fill, weight=400, anchor="start"):
    return (f'<text x="{x:.1f}" y="{y:.1f}" font-size="{size}" font-weight="{weight}" fill="{fill}" '
            f'text-anchor="{anchor}">{escape(s)}</text>')


def panel(t, x, y, w, h, title, tools, values, fmt, vmax, note=""):
    """One small panel: a title, vertical bars from a zero baseline, a value over each bar, names below."""
    out = [text(x, y + 18, title, 17, t["ink"], 600)]
    if note:
        out.append(text(x, y + 38, note, 13, t["ink2"]))
    top, base = y + 72, y + h - 44
    n = len(values)
    slot = w / n
    bw = min(56, slot - 14)
    for i, (name, v) in enumerate(zip(tools, values)):
        us = name.startswith("fetlar")
        cx = x + slot * i + slot / 2
        bh = (base - top) * (v / vmax)
        out.append(bar(cx - bw / 2, base - bh, bw, bh, t["us"] if us else t["them"]))
        out.append(text(cx, base - bh - 8, fmt(v), 14, t["ink"] if us else t["ink2"], 700 if us else 400, "middle"))
        label = "Fetlar" if name.startswith("fetlar") else name
        out.append(text(cx, base + 20, label, 12.5, t["ink"] if us else t["ink2"], 600 if us else 400, "middle"))
    out.append(f'<line x1="{x:.1f}" y1="{base:.1f}" x2="{x + w:.1f}" y2="{base:.1f}" stroke="{t["rule"]}" stroke-width="1"/>')
    return "".join(out)


def svg(t, w, h, title, subtitle, body, foot):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" '
            f'font-family="{FONT}" role="img" aria-label="{escape(title)}">'
            f'<rect width="{w}" height="{h}" rx="12" fill="{t["surface"]}"/>'
            + text(40, 52, title, 26, t["ink"], 700) + text(40, 80, subtitle, 15, t["ink2"])
            + body + "".join(text(40, h - 22 - 18 * (len(foot) - 1 - i), line, 12.5, t["muted"]) for i, line in enumerate(foot))
            + "</svg>\n")


def accuracy(t, data):
    tools, acc = data["tools"], data["accuracy"]
    W, pw, gap = 1200, 250, 40
    rows = [("recall", "Words found (recall)", "share of the words a reader sees that the tool found"),
            ("precision", "Words correct (precision)", "share of the tool's words that a reader sees")]
    body = []
    for r, (key, head, expl) in enumerate(rows):
        y0 = 120 + r * 330
        body.append(text(40, y0, head, 19, t["ink"], 700) + text(40, y0 + 22, expl, 13.5, t["ink2"]))
        for c, fmt_name in enumerate(acc):
            body.append(panel(t, 40 + c * (pw + gap), y0 + 40, pw, 270, fmt_name, tools,
                              acc[fmt_name][key], lambda v: f"{v:.1f}", 100))
    return svg(t, W, 840, "Accuracy on 112 real Office files",
               "Output compared word for word with the file's PDF: LibreOffice's for Word and Excel, PowerPoint's (plus notes) for decks.",
               "".join(body),
               ["112 files (46 Word, 36 Excel, 30 PowerPoint; 18 in Arabic). The set was tested blind once, then used during development, so this is no longer a blind result.",
                "Scores average the files a tool converted: Docling failed on 4 files and pandoc on 1 (counted as 0, Docling falls to 82.1 / 83.5). "
                "Higher is better."])


def speed(t, data):
    s = data["speed"]
    tools = s["tools"]
    W, pw, gap = 1200, 340, 50

    def times(vals, what):
        return f"{int(min(vals[1:]) / vals[0])}× {what} than the next best"  # rounded down

    panels = [
        ("Typical file", "median time per file, ms", s["median_ms"], lambda v: f"{v:.1f}" if v < 10 else f"{v:.0f}", "faster"),
        ("All 112 files", "total time, seconds", s["total_s"], lambda v: f"{v:.1f}" if v < 10 else f"{v:.0f}", "faster"),
        ("Peak memory", "largest file, GB", s["peak_gb"], lambda v: f"{v:.2f}" if v < 1 else f"{v:.1f}", "less memory"),
    ]
    body = []
    for c, (head, unit, vals, fmt, what) in enumerate(panels):
        x = 40 + c * (pw + gap)
        body.append(panel(t, x, 110, pw, 360, head, tools, vals, fmt, max(vals) * 1.05, unit))
        body.append(text(x, 486, times(vals, what), 14.5, t["ink"], 600))
    return svg(t, W, 570, "Speed and memory on the same files",
               "Each tool run alone on an Apple M5 Mac that was busy with other work. Lower is better.",
               "".join(body),
               ["Fetlar and pandoc start a new process for every file. MarkItDown and Docling were timed warm, inside one Python process, so their",
                "start-up is not counted (Docling's first import alone takes 29 s). Peak memory is the largest workbook (over 2 million cells)."])


def main():
    data = json.loads((HERE / "results.json").read_text())
    for name, t in THEMES.items():
        (HERE / f"accuracy-{name}.svg").write_text(accuracy(t, data))
        (HERE / f"speed-{name}.svg").write_text(speed(t, data))
    print(f"wrote 4 charts to {HERE}")


if __name__ == "__main__":
    main()
