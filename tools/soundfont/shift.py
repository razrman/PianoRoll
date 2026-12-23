import sys,numpy as np
sys.path.insert(0,'.')
from psola import track_marks, psola_shift

def shift_looped(x, sr, f0, r, a, b, reps=6, xfade_s=0.015):
    """Pitch shift by r keeping timing. Returns y (attack + periodic loop), loop_start, loop_end.
    The loop is taken from the processed periodic extension, using the repetition period
    that best matches, rotated so it starts in phase with the processed attack."""
    L=b-a
    loop=x[a:b]
    ext=np.concatenate([x[:b]]+[loop]*reps)
    m=track_marks(ext,sr,f0)
    ye=psola_shift(ext,sr,m,r)
    s0=a+2*L
    W=2*L
    best=None
    for d in range(L-120,L+121):
        if s0+d+W>=len(ye): break
        c=np.corrcoef(ye[s0:s0+W], ye[s0+d:s0+d+W])[0,1]
        if best is None or c>best[0]: best=(c,d)
    P=best[1]
    # choose rotation tau so that loop start matches processed signal at a
    ref=ye[a-int(0.01*sr):a+int(0.01*sr)]
    bt=None
    for tau in range(P):
        seg=ye[s0+tau:s0+tau+len(ref)]
        if len(seg)<len(ref): break
        e=np.sum((seg-ref)**2)
        if bt is None or e<bt[0]: bt=(e,tau)
    tau=bt[1]
    start=s0+tau
    newloop=ye[start:start+P].copy()
    y=np.concatenate([ye[:a], newloop])
    # crossfade the end of the attack into the loop's own preceding material (periodic)
    X=int(xfade_s*sr)
    if X>0:
        pre=ye[start-X:start]
        w=0.5-0.5*np.cos(np.pi*np.arange(X)/X)
        y[a-X:a]=(1-w)*y[a-X:a]+w*pre
    return y, a, a+P, dict(period=P, corr=best[0], tau=tau)
