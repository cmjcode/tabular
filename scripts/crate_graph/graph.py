import os,re,sys,collections,json
root=sys.argv[1]; src=os.path.join(root,'src')
mods=collections.defaultdict(list)
for dp,dn,fn in os.walk(src):
    for f in fn:
        if not f.endswith('.rs'): continue
        p=os.path.join(dp,f); rel=os.path.relpath(p,src).split(os.sep)
        m=rel[0][:-3] if len(rel)==1 else rel[0]
        mods[m].append(p)
names=set(mods)
UI=re.compile(r'\b(egui|eframe|epaint)\b')
ref=re.compile(r'\bcrate::([a-z_0-9]+)')
TAB=re.compile(r'window_egui::Tabular|&mut Tabular\b|&Tabular\b')
info={}
for m,fs in mods.items():
    lines=0;ui=0;deps=collections.Counter();tab=0;uilines=0
    for p in fs:
        t=open(p,encoding='utf-8',errors='replace').read()
        # buang modul tes inline secara kasar
        cut=t.find('#[cfg(test)]\nmod ')
        body=t if cut<0 else t[:cut]
        lines+=t.count('\n')
        if UI.search(body): ui+=1
        uilines+=len(UI.findall(body))
        tab+=len(TAB.findall(body))
        for d in ref.findall(body):
            if d in names and d!=m: deps[d]+=1
    info[m]=dict(lines=lines,files=len(fs),ui=ui,uirefs=uilines,deps=deps,tab=tab)
json.dump({m:{**v,'deps':dict(v['deps'])} for m,v in info.items()},open(sys.argv[2],'w'))
isui={m for m,v in info.items() if v['ui']>0}
print('modules',len(info),'lines',sum(v['lines'] for v in info.values()))
print('UI-touching modules',len(isui),'lines',sum(info[m]['lines'] for m in isui))
pure=names-isui
print('no-egui modules',len(pure),'lines',sum(info[m]['lines'] for m in pure))
# closure: modul tanpa egui yang (transitif) bergantung pada modul egui
tainted=set()
ch=True
while ch:
    ch=False
    for m in pure-tainted:
        if any((d in isui or d in tainted) for d in info[m]['deps']):
            tainted.add(m);ch=True
clean=pure-tainted
print('clean closure (no egui, no dep on egui modules):',len(clean),'lines',sum(info[m]['lines'] for m in clean))
print('\n== directory modules ==')
for m in sorted(mods,key=lambda m:-info[m]['lines']):
    v=info[m]
    if v['files']>1: print(f"{m:22} {v['lines']:7} files={v['files']:3} egui_files={v['ui']:3} egui_refs={v['uirefs']:5} tabular={v['tab']:4}")
print('\n== no-egui modules that directly reference egui modules (edges to cut), top ==')
rows=[]
for m in pure:
    bad={d:c for d,c in info[m]['deps'].items() if d in isui}
    if bad: rows.append((sum(bad.values()),m,bad))
for s,m,bad in sorted(rows,reverse=True)[:60]:
    print(f"{m:24} {info[m]['lines']:6}  "+', '.join(f"{d}:{c}" for d,c in sorted(bad.items(),key=lambda x:-x[1])[:8]))
print('direct offenders',len(rows))
print('\n== which egui modules are the targets (in-degree from no-egui modules) ==')
tg=collections.Counter();tm=collections.Counter()
for s,m,bad in rows:
    for d,c in bad.items(): tg[d]+=c; tm[d]+=1
for d,c in tg.most_common(25): print(f"{d:24} refs={c:5} from_modules={tm[d]:3} egui_files={info[d]['ui']}/{info[d]['files']} egui_refs={info[d]['uirefs']}")
print('\n== egui modules with FEW egui refs (candidates to make headless) ==')
for m in sorted(isui,key=lambda m:info[m]['uirefs']):
    v=info[m]
    if v['uirefs']<=12: print(f"{m:24} lines={v['lines']:6} egui_refs={v['uirefs']:3} egui_files={v['ui']}/{v['files']}")
