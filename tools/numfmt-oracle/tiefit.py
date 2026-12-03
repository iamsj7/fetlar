import json, math
pts=[]
for cf,of in [("tie2.json","tie2_out.json"),("tie.json","tie_out.json"),("misc.json","misc_out.json")]:
    c=json.load(open(cf)); o=json.load(open(of))
    for (v,f),x in zip(c,o):
        if f=="hh:mm:ss":
            h,m,s=map(int,x.split(":")); pts.append((float('%.16G'%v),h*3600+m*60+s))
print(len(pts))
def A(v): return math.floor(v*86400+0.5)%86400
def B(v):
    fr=v-math.floor(v); return math.floor(fr*86400+0.5)%86400
def D(v):
    fr=v-math.floor(v); t=fr*24; h=math.floor(t); t=(t-h)*60; m=math.floor(t); t=(t-m)*60; return (h*3600+m*60+math.floor(t+0.5))
def D2(v):
    fr=v-math.floor(v); t=fr*24; h=math.floor(t); t=(t-h)*60; m=math.floor(t); t=(t-m)*60; s=math.floor(t+0.5); 
    return (h*3600+m*60+s)%86400
def E(v):
    fr=v-math.floor(v); return round(fr*86400)%86400
def F(v):  # product in whole serial, half-even
    return round(v*86400)%86400
def G(v):  # truncate microseconds ( *1e6 ) then half-up
    fr=v-math.floor(v); us=math.floor(fr*86400e6+0.5); return ((us+500000)//1000000)%86400
def H(v):
    fr=v-math.floor(v); return math.floor(fr*864000+0.5+0)//10%86400  # tenths then truncate
def I(v): # float rounding via v*86400 - 0.5 ceil
    return math.ceil(v*86400-0.5)%86400
def J(v):
    p=v*86400; return (math.floor(p) + (1 if p-math.floor(p)>0.5 else 0))%86400
def K(v):
    fr=v-math.floor(v); p=fr*86400; return (math.floor(p) + (1 if p-math.floor(p)>0.5 else 0))%86400
def L(v):
    # day fraction rounded to 1e-? : try 12 decimals
    fr=round(v-math.floor(v),11); return math.floor(fr*86400+0.5)%86400
for name,fn in [("A",A),("B",B),("D",D2),("E",E),("F",F),("G",G),("I",I),("J",J),("K",K),("L",L)]:
    bad=sum(1 for v,x in pts if fn(v)!=x)
    print(name,bad)
from decimal import Decimal, getcontext
getcontext().prec=50
print("--- B mismatches")
for v,x in pts:
    if B(v)!=x:
        ex=(Decimal(v)-Decimal(math.floor(v)))*86400
        print(repr(v), x, B(v), float(ex-int(ex)) , "base", math.floor(v))
