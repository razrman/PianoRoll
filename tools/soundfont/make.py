import sys,json,math
import numpy as np
sys.path.insert(0,'.')
from simx import samples
from build3 import correction_curve, resample_curve, write_sf2
from stats import loop_stats, avg

import os
ORIG=os.environ.get('GU_ORIG','GU-orig.sf2')
CFG=json.load(open(sys.argv[1]))
out=sys.argv[2]
pcm,H=samples(ORIG)
repl={}; report={}
for name,c in CFG.items():
    s=H[name]; st,en,ls,le,sr,root=s[1:7]
    x=np.array(pcm[st:en]); f0=440*2**((root-69)/12)
    a=int(round(c['a']*sr)); b=int(round(c['b']*sr))
    y0,tr0=loop_stats(x,a,b,sr,f0)
    m0,w0,_=avg(tr0,a/sr,b/sr)
    shift=c.get('shift', -(m0+w0)/2)
    cc=correction_curve(len(x),sr,c['blend0'],c['a'],shift)
    y,u=resample_curve(x,cc)
    A=int(round(u[a])); B=int(round(u[b]))
    # include through mapped b, data ends at mapped end of original sample
    data=y[:int(round(u[len(x)-1]))+1]
    repl[name]=dict(data=data,loop_start=A,loop_end=B,guard=46)
    y1,tr1=loop_stats(data,A,B,sr,f0)
    m1,w1,_=avg(tr1,A/sr,B/sr)
    report[name]=dict(src_a=a/sr,src_b=b/sr,src_len=(b-a)/sr,new_a=A/sr,new_b=B/sr,new_len=(B-A)/sr,shift=shift,
        before_plain=m0,before_w=w0,after_plain=m1,after_w=w1,new_sample_len=len(data)/sr)
    print('%-10s loop src %.4f-%.4f (%.4fs) -> new %.4f-%.4f (%.4fs) shift %+.1f | before plain %+.1f w %+.1f | after plain %+.1f w %+.1f'%(name,a/sr,b/sr,(b-a)/sr,A/sr,B/sr,(B-A)/sr,shift,m0,w0,m1,w1))
write_sf2(ORIG,out,repl)
json.dump(report,open(out+'.json','w'),indent=1)
