import sys,math
import numpy as np
sys.path.insert(0,'.')
from analyze import pitch_at
from simx import samples

def ext_signal(x,a,b,reps=3):
    """x[0:b] followed by the loop x[a:b] repeated, so pitch can be measured up to the loop end."""
    return np.concatenate([x[:b]]+[x[a:b]]*reps)

def ptrack(y,sr,f0,hop_s=0.004,t0=0.0,t1=None):
    hop=int(hop_s*sr); out=[]
    t1 = len(y)/sr if t1 is None else t1
    k=int(t0*sr)
    while k+hop < len(y) and k/sr < t1:
        c=k+hop//2; w=int(0.0125*sr); e=y[max(0,c-w):c+w]
        rms=math.sqrt(float(np.mean(e*e)))
        out.append((c/sr, rms, pitch_at(y,c,sr,f0)))
        k+=hop
    return out
