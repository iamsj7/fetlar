import json, datetime
base=datetime.date(1899,12,30)
def ser(y,m,d): return (datetime.date(y,m,d)-base).days
lcids=["401","801","C01","1001","1401","1801","1C01","2001","2401","2801","2C01","3001","3401","3801","3C01","4001"]
dates=[ser(2026,m,1+ (m%7)) for m in range(1,13)]+[ser(2026,1,d) for d in range(1,8)]
cases=[]
for l in lcids:
    for d in dates:
        for f in ["dddd mmmm","ddd mmm","mmmmm"]:
            cases.append([d,"[$-%s]%s"%(l,f)])
    for t in [0.25,0.75,0.5,0.0,0.999]:
        for f in ["h:mm AM/PM","h:mm A/P","hh:mm am/pm"]:
            cases.append([46082+t,"[$-%s]%s"%(l,f)])
# other forms
for f in ["[$-ar-SA]dddd mmmm","[$-ar-EG]dddd mmmm","[$-0401]dddd mmmm","[$-409]dddd mmmm","[$-1409]dddd","[$-4009]dddd","[$-ar]dddd","[$-801]AM/PM h","[$-F800]dddd, mmmm dd, yyyy","[$-F400]h:mm:ss AM/PM","[$-401]","[$-1]","[$-E]dddd","[$-040C]dddd mmmm"]:
    cases.append([46082.75,f])
json.dump(cases,open("loc.json","w")); print(len(cases))
