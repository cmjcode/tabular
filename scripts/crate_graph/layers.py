import json,sys,collections
g=json.load(open(sys.argv[1]))
# modul egui yang ikatannya tipis/komentar: dianggap headless setelah Tahap 1
fix={'models','config','repo_scan','connection','agent','security_audit','connection_env','repo_setup','env_matrix','log_view','sftp','dev_tools','terminal','diagram_flow','repo_links','url_opener','http_env','diagram_design','search_match','diagram_flow_play','diagram_history'}
H={m for m,v in g.items() if v['ui']==0}|fix
H-={'main','lib'}
U=set(g)-H-{'main','lib'}
print('H modules',len(H),'lines',sum(g[m]['lines'] for m in H)); print('U modules',len(U),'lines',sum(g[m]['lines'] for m in U))
print('\n== back-edges H -> U (must be cut) ==')
tot=0
for m in sorted(H):
    bad={d:c for d,c in g[m]['deps'].items() if d in U}
    if bad:
        tot+=sum(bad.values()); print(f"{m:22}", ', '.join(f"{d}:{c}" for d,c in sorted(bad.items(),key=lambda x:-x[1])))
print('total refs',tot)
# SCC di dalam H (Tarjan)
sys.setrecursionlimit(10000)
idx={};low={};st=[];on=set();out=[];c=[0]
def sc(v):
    idx[v]=low[v]=c[0];c[0]+=1;st.append(v);on.add(v)
    for w in g[v]['deps']:
        if w not in H: continue
        if w not in idx: sc(w);low[v]=min(low[v],low[w])
        elif w in on: low[v]=min(low[v],idx[w])
    if low[v]==idx[v]:
        comp=[]
        while True:
            w=st.pop();on.discard(w);comp.append(w)
            if w==v:break
        out.append(comp)
for v in H:
    if v not in idx: sc(v)
big=[c for c in out if len(c)>1]
print('\n== SCC inside H ==')
for comp in sorted(big,key=len,reverse=True):
    print(len(comp),'modules',sum(g[m]['lines'] for m in comp),'lines:',' '.join(sorted(comp)))
inb=set().union(*big) if big else set()
single=[m for m in H if m not in inb]
print('\nacyclic H modules',len(single),'lines',sum(g[m]['lines'] for m in single))
# daun: H tanpa dep ke crate sama sekali
leaf=[m for m in single if not [d for d in g[m]['deps'] if d in g]]
print('leaf (no crate deps at all):',len(leaf),sum(g[m]['lines'] for m in leaf)); print(' '.join(sorted(leaf)))
# di bawah SCC besar: modul yang hanya bergantung pada daun / satu sama lain, tidak pada SCC
below=set(leaf);ch=True
while ch:
    ch=False
    for m in single:
        if m in below: continue
        if all((d in below) for d in g[m]['deps'] if d in g): below.add(m);ch=True
print('\nbelow-the-cycle set (deps only on each other):',len(below),sum(g[m]['lines'] for m in below)); print(' '.join(sorted(below)))
# di atas SCC: modul H yang tidak dirujuk oleh anggota SCC
if big:
    core=max(big,key=len)
    used=set()
    for m in core: used|=set(g[m]['deps'])
    # closure ke bawah dari core
    need=set(core);ch=True
    while ch:
        ch=False
        for m in list(need):
            for d in g[m]['deps']:
                if d in H and d not in need: need.add(d);ch=True
    above=H-need
    print('\ncore SCC + everything it needs:',len(need),sum(g[m]['lines'] for m in need))
    print('H modules NOT needed by core SCC (can be separate crates above it):',len(above),sum(g[m]['lines'] for m in above))
    for m in sorted(above,key=lambda m:-g[m]['lines'])[:60]: print(f"  {m:24}{g[m]['lines']:6}")
    print('\n== edges inside core SCC that create the cycle: who points to whom (top) ==')
    for m in sorted(core,key=lambda m:-g[m]['lines']):
        print(f"  {m:20}{g[m]['lines']:6} -> "+', '.join(f"{d}:{c}" for d,c in sorted(g[m]['deps'].items(),key=lambda x:-x[1]) if d in core))
print('\n== U internals: U modules referenced by window_egui only? biggest U ==')
for m in sorted(U,key=lambda m:-g[m]['lines'])[:12]: print(f"  {m:24}{g[m]['lines']:7}")
