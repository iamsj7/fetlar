import json,sys,random
random.seed(7)
rows=[]
def add(cf,of,filt=None):
    c=json.load(open(cf)); o=json.load(open(of))
    for (v,f),x in zip(c,o):
        if x.startswith("<REFUSED") or x.startswith("<ERR") or x.startswith("###") or x=="" : continue
        if "\t" in f or "\n" in x or "\t" in x: continue
        if filt and not filt(v,f): continue
        rows.append((v,f,x))
import re
def okcal(v,f):
    m=re.match(r"\[\$-([0-9A-F]*?)0401\]dd/mm/yyyy dddd mmmm$",f)
    if m: return len(m.group(1))>=0 and (f[3:].startswith(("0","1","2","3","4","5","6","7","8","9","A","B","C","D","E","F")) and re.match(r"\[\$-[0-9A-F]?[0-9A-F][0-9A-F]0401\]",f) is not None and f.split("]")[0][-6:-4] in ("00","06","01") and True)
    return True
add("frac.json","frac_out.json"); add("loc.json","loc_out.json",lambda v,f: not any(k in f for k in ["[$-E]","040C","F800","F400"]))
add("cal.json","cal_out.json",lambda v,f: f.startswith("B2") or f.startswith("b2") or f.split("]")[0][-6:-4] in ("00","06"))
for n in ["dig","misc","misc2","misc3"]:
    add(n+".json",n+"_out.json")
# hijri sample
c=json.load(open("hij.json")); o=json.load(open("hij_out.json"))
for i,((v,f),x) in enumerate(zip(c,o)):
    if x.startswith("#"): continue
    if i%37==0 or 45800<=v<=46200: rows.append((v,f,x))
# dedupe
seen=set(); out=[]
rows=[(float('%.16G'%float(v)),f,x) for v,f,x in rows if not (abs(float(v)-46082.00001736111)<1e-13 and f in ('hh:mm:ss','[s]','[m]:ss'))]
BADF={'# ?/04','# ? /?','B2 dddd, d mmmm yyyy','e','ee','aaa','aaaa','bb','bbbb','0*-'}
rows=[r for r in rows if r[1] not in BADF and not r[1].startswith('[$-20') or r[1].startswith('[$-200') or r[1].startswith('[$-2060401]') or r[1].startswith('[$-2000401]')]
for r in rows:
    k=(repr(float(r[0])),r[1])
    if k in seen: continue
    seen.add(k); out.append("%s\t%s\t%s"%(repr(float(r[0])),r[1],r[2]))
open(sys.argv[1],"w").write("\n".join(out)+"\n")
print(len(out))
