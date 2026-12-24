import sys,subprocess,os,re
from concurrent.futures import ThreadPoolExecutor
sys.stdout.reconfigure(encoding="utf-8")
X,f,out=sys.argv[1:4]; os.makedirs(out,exist_ok=True)
parts=open(f,encoding="utf8").read().split("//# ")[1:]
def go(a):
    i,p=a; name,body=p.split("\n",1); q=f"{out}/p{i}.xoco"; open(q,"w",encoding="utf8").write(body)
    r=subprocess.run([X,"run",q],capture_output=True,timeout=60,input=b"")
    o=r.stdout.decode("utf8","replace").strip().replace("\r",""); e=r.stderr.decode("utf8","replace")
    m=re.findall(r"^(?:error|warning).*|^  +\d+ \|.*|^ +\d+ \|.*|^ +\| +\^.*|= help.*|The program stopped.*|bug in.*|panicked.*",e,re.M)
    return f"[{r.returncode}] {name}: {' / '.join(o.splitlines())[:300]}"+("\n      "+"\n      ".join(x.strip() for x in m[:5]) if m else "")
with ThreadPoolExecutor(8) as ex:
    for r in ex.map(go,enumerate(parts)): print(r)
