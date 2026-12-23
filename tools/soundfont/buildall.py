# Build the treated GeneralUser GS bank.
# usage: buildall.py cfg.json out.sf2 [base.sf2]
# Each cfg entry: {a, b (source seconds), blend0, shift?, mode: 'loop'|'keeploop', soften: bool}
#   mode 'loop'     : new loop a..b, sample ends at b (+guard), as in the approved cello v2
#   mode 'keeploop' : original loop points kept (mapped through the pitch correction)
import sys,json
import numpy as np
sys.path.insert(0,'.')
from simx import samples
from build3 import correction_curve, resample_curve, write_sf2
from stats import loop_stats, avg, envdb
from even_slow import even_slow

import os
ORIG=os.environ.get('GU_ORIG','GU-orig.sf2')
CFG=json.load(open(sys.argv[1])); out=sys.argv[2]
base=sys.argv[3] if len(sys.argv)>3 else 'GU-orig.sf2'
pcm,H=samples(ORIG)

def swing(y,sr,t0,t1):
    ev=envdb(y,sr,0.004,0.02,t0,t1)
    d=np.array([v for _,v in ev]); return float(np.percentile(d,97)-np.percentile(d,3))

repl={}; report={}
for name,c in CFG.items():
    s=H[name]; st,en,ls,le,sr,root=s[1:7]
    x=np.array(pcm[st:en]); f0=440*2**((root-69)/12)
    oa=ls-st; ob=le-st
    y0,tr0=loop_stats(x,oa,ob,sr,f0)
    m0,w0,_=avg(tr0,oa/sr,ob/sr)
    mode=c.get('mode','loop')
    if mode=='loop':
        a=int(round(c['a']*sr)); b=int(round(c['b']*sr))
    else:
        a=oa; b=ob
    ys,trs=loop_stats(x,a,b,sr,f0)
    ms,ws,_=avg(trs,a/sr,b/sr)
    shift=c.get('shift', (-c.get('tune',0.0) - (ms+ws)/2) if ms is not None else 0.0)
    if abs(shift)>1e-9:
        cc=correction_curve(len(x),sr,c.get('blend0',0.15),c.get('blend1',a/sr),shift)
        y,u=resample_curve(x,cc)
    else:
        y=x.astype(float); u=np.arange(len(x),dtype=float)
    A=int(round(u[a])); B=int(round(u[b]))
    OA=int(round(u[oa])); OB=int(round(u[ob]))
    if mode=='loop':
        data=y[:B]
        LA,LB=A,B
    else:
        end=int(round(u[len(x)-1]))+1
        data=y[:end]
        LA,LB=OA,OB
    sw_before=swing(ys,sr,a/sr,a/sr+3*(b-a)/sr)
    if c.get('soften',True):
        ev=np.array(even_slow(list(data[LA:LB]),sr,0.035,0.5,0.3))
        # keep level of the loop: even_slow already normalises RMS
        if mode=='loop':
            data=np.concatenate([data[:LA],ev])
        else:
            data=data.copy(); data[LA:LB]=ev
            # even the guard/tail after loop end periodically
            L=LB-LA
            for k in range(LB,len(data)):
                data[k]=ev[(k-LA)%L]
    repl[name]=dict(data=data,loop_start=LA,loop_end=LB,guard=46)
    y1,tr1=loop_stats(data,LA,LB,sr,f0)
    m1,w1,_=avg(tr1,LA/sr,LB/sr)
    sw_after=swing(y1,sr,LA/sr,LA/sr+3*(LB-LA)/sr)
    report[name]=dict(mode=mode,src_a=a/sr,src_b=b/sr,new_a=LA/sr,new_b=LB/sr,loop_len=(LB-LA)/sr,shift=shift,
        orig_loop_plain=m0,orig_loop_w=w0,src_plain=ms,src_w=ws,after_plain=m1,after_w=w1,
        swing_src=sw_before,swing_after=sw_after)
    f=lambda v:'  -- ' if v is None else '%+5.1f'%v
    print('%-20s %-8s loop %.4f-%.4f (%.3fs) shift %+5.1f | orig-loop %s/%s  src-loop %s/%s -> after %s/%s | swing %.2f -> %.2f'%(name,mode,LA/sr,LB/sr,(LB-LA)/sr,shift,f(m0),f(w0),f(ms),f(ws),f(m1),f(w1),sw_before,sw_after))
write_sf2(base,out,repl)
json.dump(report,open(out+'.json','w'),indent=1)
