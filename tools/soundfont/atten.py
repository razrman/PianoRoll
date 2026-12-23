
import sys,struct
src,dst=sys.argv[1],sys.argv[2]
att={}
for a in sys.argv[3:]:
    n,v=a.split('='); att[n]=int(v)
d=bytearray(open(src,'rb').read())
def chunks(buf,start,end):
    p=start
    while p+8<=end:
        cid=bytes(buf[p:p+4]); sz=struct.unpack('<I',buf[p+4:p+8])[0]
        yield cid,p,p+8,p+8+sz
        p+=8+sz+(sz&1)
top=list(chunks(d,12,len(d)))
pd=[(p,s,e) for cid,p,s,e in top if cid==b'LIST' and d[s:s+4]==b'pdta'][0]
subs={cid:(pp,ss,ee) for cid,pp,ss,ee in chunks(d,pd[1]+4,pd[2])}
def recs(name,size):
    pp,ss,ee=subs[name.encode()]
    return [bytes(d[ss+i*size:ss+(i+1)*size]) for i in range((ee-ss)//size)]
inst=recs('inst',22); ibag=recs('ibag',4); igen=recs('igen',4); shdr=recs('shdr',46)
iname=lambda r:r[:20].split(b'\0')[0].decode('latin1')
ib=[struct.unpack('<HH',r) for r in ibag]
ig=[struct.unpack('<HH',r) for r in igen]
snames=[r[:20].split(b'\0')[0].decode('latin1') for r in shdr]
new_ib=[]; new_ig=[]
changed=[]
for ii in range(len(inst)-1):
    start=struct.unpack('<H',inst[ii][20:22])[0]; end=struct.unpack('<H',inst[ii+1][20:22])[0]
    inst_start=len(new_ib)
    inst[ii]=inst[ii][:20]+struct.pack('<H',inst_start)
    for zi in range(start,end):
        gs=ig[ib[zi][0]:ib[zi+1][0]]
        gd=dict(gs)
        new_ib.append((len(new_ig),0))
        if 53 in gd and snames[gd[53]] in att and iname(inst[ii]) in ('Cello_P','Cello_M','Cello_F'):
            v=att[snames[gd[53]]]
            gs2=[]; done=False
            for op,amt in gs:
                if op==48:
                    amt=amt+v; done=True
                if op==53 and not done:
                    gs2.append((48,v)); done=True
                gs2.append((op,amt))
            if not done: gs2.append((48,v))
            changed.append((iname(inst[ii]),snames[gd[53]],v))
            new_ig.extend(gs2)
        else:
            new_ig.extend(gs)
inst[-1]=inst[-1][:20]+struct.pack('<H',len(new_ib))
new_ib.append((len(new_ig),0))
def chunk(cid,body): return cid+struct.pack('<I',len(body))+body+(b'\0' if len(body)&1 else b'')
igen_b=b''.join(struct.pack('<HH',*g) for g in new_ig)+struct.pack('<HH',0,0)
ibag_b=b''.join(struct.pack('<HH',*g) for g in new_ib)
inst_b=b''.join(inst)
out=bytearray(d[:12])
for cid,p,s,e in top:
    if cid==b'LIST' and d[s:s+4]==b'pdta':
        body=bytearray(b'pdta')
        for c,pp,ss,ee in chunks(d,s+4,e):
            raw=bytes(d[ss:ee])
            if c==b'inst': raw=inst_b
            elif c==b'ibag': raw=ibag_b
            elif c==b'igen': raw=igen_b
            body+=chunk(c,raw)
        out+=chunk(b'LIST',bytes(body))
    else:
        out+=d[p:p+8+(e-s)+((e-s)&1)]
struct.pack_into('<I',out,4,len(out)-8)
open(dst,'wb').write(out)
print('changed',len(changed),sorted(set(changed)))

