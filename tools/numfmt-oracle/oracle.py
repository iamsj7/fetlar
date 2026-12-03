# usage: uv run --with xlsxwriter oracle.py cases.json out.json   (cases: [[value, fmt], ...])
import json, sys, subprocess, os, xlsxwriter
cases = json.load(open(sys.argv[1]))
box = os.path.expanduser("~/Library/Containers/com.microsoft.Excel/Data/fetlar-numfmt")
os.makedirs(box, exist_ok=True)
f = os.path.join(box, "t.xlsx")
chunks=[]; cur=[]; fm=set()
for c in cases:
    flag = lambda case: bool(case[2]) if len(case) > 2 else False   # 1904 workbook?
    if (cur and flag(c) != flag(cur[0])) or (c[1] not in fm and len(fm)>=100):
        chunks.append(cur); cur=[]; fm=set()
    fm.add(c[1]); cur.append(c)
if cur: chunks.append(cur)
def run(ch):
    wb = xlsxwriter.Workbook(f, {'date_1904': bool(ch[0][2:] and ch[0][2])}); ws = wb.add_worksheet(); ws.set_column(0, 0, 120); fmts = {}
    for i, (v, code, *_x) in enumerate(ch):
        if code not in fmts: fmts[code] = wb.add_format({"num_format": code})
        ws.write_number(i, 0, v, fmts[code])
    wb.close()
    n = len(ch)
    script = f'''
tell application "Microsoft Excel"
  set display alerts to false
  open workbook workbook file name ((POSIX file "{f}") as text) update links do not update links
  set w to active workbook
  set r to string value of range "A1:A{n}" of active sheet
  close w saving no
  set AppleScript's text item delimiters to character id 30
  return r as text
end tell'''
    try:
        r = subprocess.run(["osascript", "-e", script], capture_output=True, text=True, timeout=45)
    except subprocess.TimeoutExpired:
        # A dialog is blocking Excel: kill it (as office.sh does) and start clean.
        subprocess.run(["pkill","-x","Microsoft Excel"]); import time; time.sleep(2)
        subprocess.run(["pkill","-9","-x","Microsoft Excel"]); subprocess.run(["open","-ga","Microsoft Excel"]); time.sleep(8)
        class r: returncode=1; stdout=""
    if r.returncode:
        subprocess.run(["osascript","-e",'tell application "Microsoft Excel" to close every workbook saving no'])
        if len(ch)==1: return ["<REFUSED>"]
        h=len(ch)//2
        return run(ch[:h])+run(ch[h:])
    out=r.stdout.rstrip("\n").split("\x1e")
    return out+[""]*(len(ch)-len(out))
res=[]
for ch in chunks: res+=run(ch)
json.dump(res, open(sys.argv[2], "w"), ensure_ascii=False)
for cs, o in zip(cases, res): print(repr(cs[0]), cs[1], "=>", repr(o))
