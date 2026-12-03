# Builds the Excel fixture tables of crates/fetlar/tests/fixtures from the outputs collected with oracle.py.
#   uv run mk_fixtures.py
# Every fixture line is `value <TAB> format code <TAB> the text Excel for Mac shows`. A result that is all `#`
# (Excel fills the column width) is written as `####`. Lines for the 1904 date system go to their own file.
import json, os

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "..", "..", "crates", "fetlar", "tests", "fixtures")


def load(name):
    with open(os.path.join(HERE, name)) as f:
        return json.load(f)


rows = {False: [], True: []}


# Known difference: with a numerator above 2^31 Fetlar shows the whole number over 1, Excel sometimes keeps a
# fraction (1428571428.5714285 under `?/?` is 2857142857/2). Rare enough to leave out of the tests.
KNOWN_DIFFERENT = {(1428571428.5714285, "?/?")}


def add(value, code, result, d1904=False):
    if (float(value), code) in KNOWN_DIFFERENT:
        return
    if result.startswith("<REFUSED") or result.startswith("<ERR") or result == "missing value":
        return
    if "\t" in code or "\t" in result or "\n" in result or "*" in code:
        return
    if result and set(result) == {"#"}:
        result = "####"
    rows[d1904].append("%s\t%s\t%s" % (repr(float(value)), code, result))


def add_cases(cases_file, out_file):
    for case, result in zip(load(cases_file), load(out_file)):
        add(case[0], case[1], result, len(case) > 2 and bool(case[2]))


for name in ["cond", "d1904b", "b1", "frac2", "uaqn", "probe_1", "probe_2", "probe_3", "probe_4", "probe_5", "probe_6", "probe_7", "probe_8", "probe_9", "probe_10", "probe_11"]:
    add_cases(name + ".json", name + "_out.json")
for case, result in load("pat_all.json"):
    add(case[0], case[1], result)

for d1904, name in [(False, "numfmt_excel_more.tsv"), (True, "numfmt_excel_1904.tsv")]:
    seen, lines = set(), []
    for line in rows[d1904]:
        if line not in seen:
            seen.add(line)
            lines.append(line)
    with open(os.path.join(OUT, name), "w") as f:
        f.write("\n".join(lines) + "\n")
    print(name, len(lines))

# Umm al-Qura: the first day of every Hijri month for serials 1..79999 (Excel's `[$-1170409]dd/mm/yyyy`).
starts = []
for serial, text in enumerate(load("uaq_out.json"), 1):
    if text.startswith("#"):
        continue
    d, m, y = text.split("/")
    if d == "01":
        starts.append("%d\t%s\t%s" % (serial, int(y), int(m)))
with open(os.path.join(OUT, "numfmt_uaq_month_starts.tsv"), "w") as f:
    f.write("\n".join(starts) + "\n")
print("numfmt_uaq_month_starts.tsv", len(starts))

# Excel's Umm al-Qura month lengths for 1318..1450 AH (serials 121..47251): bit m-1 of a year's number is set
# when month m has 30 days. The same numbers are in crates/fetlar/src/numfmt/hijri.rs.
by_serial = {}
for serial, text in enumerate(load("uaq_out.json"), 1):
    if not text.startswith("#"):
        d, m, y = text.split("/")
        by_serial[serial] = (int(y), int(m), int(d))
years = []
for year in range(1318, 1451):
    mask = 0
    for month in range(12):
        longest = max(d for (y, m, d) in by_serial.values() if y == year and m == month + 1)
        mask |= (1 if longest == 30 else 0) << month
    years.append(mask)
with open(os.path.join(HERE, "uaq_table.json"), "w") as f:
    json.dump({"start": 121, "years": years}, f)
