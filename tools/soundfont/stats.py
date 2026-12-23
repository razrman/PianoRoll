import sys,math
import numpy as np
sys.path.insert(0,'.')
from analyze import pitch_at
from ext_pitch import ext_signal, ptrack

def loop_stats(x,a,b,sr,f0,hop_s=0.004,reps=4):
    """Pitch/level stats over the looped region, measured on the held signal (loop repeated)."""
    y=ext_signal(x,a,b,reps)
    L=(b-a)/sr
    tr=ptrack(y,sr,f0,hop_s,a/sr,(b-a)/sr*reps + a/sr - 0.0)
    return y,tr

def avg(tr,t0,t1):
    v=[(p,r) for t,r,p in tr if t0<=t<t1 and p is not None]
    if not v: return None,None,0
    p=np.array([q for q,_ in v]); w=np.array([r*r for _,r in v])
    return float(p.mean()), float((p*w).sum()/w.sum()), len(v)

def envdb(y,sr,hop_s=0.004,win=0.02,t0=0,t1=None):
    hop=int(hop_s*sr); w=int(win*sr); out=[]
    t1=len(y)/sr if t1 is None else t1
    k=int(t0*sr)
    while k<t1*sr and k<len(y):
        e=y[max(0,k-w//2):k+w//2]
        out.append((k/sr, 20*math.log10(np.sqrt(np.mean(e*e))+1e-9)))
        k+=hop
    return out
