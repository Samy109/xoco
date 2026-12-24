import sys,random,re,glob,subprocess,os,time
from concurrent.futures import ThreadPoolExecutor
sys.stdout.reconfigure(encoding="utf-8")
J,root,out=sys.argv[1:4]; random.seed(int(sys.argv[4]) if len(sys.argv)>4 else 77); os.makedirs(out,exist_ok=True)
src=[open(f,encoding="utf8").read() for f in glob.glob(root+"/tests/ok/*.xoco")+glob.glob(root+"/examples/*.xoco") if "modules" not in f and "guess" not in f]
tok=re.compile(r"\w+|\s+|\"[^\"\n]*\"|.",re.S)
def mutate(s):
    t=tok.findall(s); idx=[i for i,x in enumerate(t) if x.strip()]
    for _ in range(random.choice([1,1,2])):
        i,j=random.choice(idx),random.choice(idx); k=random.random()
        if k<.35: t[i]=""
        elif k<.7: t[i]=t[j]
        elif k<.85: t[i],t[j]=t[j],t[i]
        else: t[i]=t[i]+" "+t[i]
    return "".join(t)
end=time.time()+55
def job(n):
    if time.time()>end: return None
    p=f"{out}/m{n}.xoco"; open(p,"w",encoding="utf8").write(muts[n])
    try: r=subprocess.run([J,"check",p],capture_output=True,timeout=10)
    except subprocess.TimeoutExpired: return ("HANG",p,"")
    e=r.stderr.decode("utf8","replace")
    if "panicked" in e or r.returncode not in (0,1): return ("PANIC",p,e[-400:])
    if r.returncode==0:
        r=subprocess.run([J,"build",p,"-o",p+".exe"],capture_output=True,timeout=60)
        e=r.stderr.decode("utf8","replace")
        if os.path.exists(p+".exe"): os.remove(p+".exe")
        if "bug in the" in e or "panicked" in e: return ("BUG",p,"\n".join(re.findall(r"^error.*",e,re.M)[:4]))
        return ("built",p,"")
    return ("ok" if r.returncode==0 else "rejected",p,"")
muts=[mutate(random.choice(src)) for _ in range(6000)]
with ThreadPoolExecutor(6) as ex: rs=[r for r in ex.map(job,range(len(muts))) if r]
from collections import Counter; print(Counter(r[0] for r in rs))
seen=set()
for k,p,e in rs:
    if k in("PANIC","BUG","HANG"):
        key=re.sub(r"\d+|`[^`]*`","",e)[:160]
        if key not in seen: seen.add(key); print("--",k,p,"\n",e)
