
import struct,sys
def load(path):
    d=open(path,"rb").read()
    def chunks(buf,start,end):
        p=start
        while p+8<=end:
            cid=buf[p:p+4]; sz=struct.unpack("<I",buf[p+4:p+8])[0]
            yield cid,p+8,p+8+sz
            p+=8+sz+(sz&1)
    lst={}
    for cid,s,e in chunks(d,12,len(d)):
        if cid==b"LIST":
            for c2,s2,e2 in chunks(d,s+4,e): lst[c2]=(s2,e2)
    def recs(name,size,fmt):
        s,e=lst[name]; out=[]
        for p in range(s,e,size): out.append(struct.unpack(fmt,d[p:p+size]))
        return out
    phdr=recs(b"phdr",38,"<20sHHHIII")
    pbag=recs(b"pbag",4,"<HH")
    pgen=recs(b"pgen",4,"<HH")
    inst=recs(b"inst",22,"<20sH")
    ibag=recs(b"ibag",4,"<HH")
    igen=recs(b"igen",4,"<HH")
    shdr=recs(b"shdr",46,"<20sIIIIIBbHH")
    return d,phdr,pbag,pgen,inst,ibag,igen,shdr
def nm(b): return b.split(b"\0")[0].decode("latin1")
def gens(arr,a,b):
    g={}
    for i in range(a,b):
        op,amt=arr[i]; g[op]=amt
    return g
def dump(path,bank,prog):
    d,phdr,pbag,pgen,inst,ibag,igen,shdr=load(path)
    for pi,p in enumerate(phdr[:-1]):
        if p[1]!=prog or p[2]!=bank: continue
        print("PRESET",nm(p[0]))
        for bi in range(p[3],phdr[pi+1][3]):
            pg=gens(pgen,pbag[bi][0],pbag[bi+1][0])
            if 41 not in pg: print(" pglobal",pg); continue
            ii=pg[41]
            for zi in range(inst[ii][1],inst[ii+1][1]):
                ig=gens(igen,ibag[zi][0],ibag[zi+1][0])
                if 53 not in ig: print("  iglobal",{k:(v if k!=43 else (v&0xff,v>>8)) for k,v in ig.items()}); continue
                s=shdr[ig[53]]
                kr=ig.get(43, pg.get(43)); vr=ig.get(44, pg.get(44))
                def rng(x): return "-" if x is None else "%d-%d"%(x&0xff,x>>8)
                att=ig.get(48,0)
                # attenuation signed?
                if att>32767: att-=65536
                print("  zone",zi,"smp",ig[53],nm(s[0]),"key",rng(kr),"vel",rng(vr),"pkr",rng(pg.get(43)),"pvel",rng(pg.get(44)),"att",att,"root",s[6],"scaleTune",ig.get(56),"initAtten preset",pg.get(48))
if __name__=="__main__":
  for bp in sys.argv[1:]:
    b,p=bp.split(":"); dump("GU-orig.sf2",int(b),int(p))
