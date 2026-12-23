import numpy as np

def track_marks(x, sr, f0, t_start=0.0):
    """Pitch-synchronous marks by waveform-peak tracking with adaptive period.
    Returns mark positions (float samples) covering the signal."""
    n=len(x)
    P0=sr/f0
    # estimate local period with autocorrelation in windows
    hop=int(0.02*sr); win=int(0.06*sr)
    ts=[]; per=[]
    for c in range(win//2, n-win//2, hop):
        seg=x[c-win//2:c+win//2].astype(float); seg=seg-seg.mean()
        lo=int(P0*0.75); hi=int(P0*1.3)
        ac=np.array([np.dot(seg[:-k],seg[k:])/ (np.sqrt(np.dot(seg[:-k],seg[:-k])*np.dot(seg[k:],seg[k:]))+1e-12) for k in range(lo,hi+1)])
        k=int(np.argmax(ac))
        if 0<k<len(ac)-1:
            a,b,cc=ac[k-1],ac[k],ac[k+1]; d=(a-cc)/(2*(a-2*b+cc)+1e-12)
        else: d=0
        ts.append(c); per.append(lo+k+d)
    ts=np.array(ts); per=np.array(per)
    def period(i):
        return float(np.interp(i, ts, per))
    # start near t_start at a local maximum of the lowpassed signal
    k=max(3,int(P0/6)); ker=np.hanning(2*k+1); sm=np.convolve(x,ker/ker.sum(),mode='same')
    s=int(t_start*sr)+int(P0)
    seg=sm[s:s+int(2*P0)]
    m0=s+int(np.argmax(seg))
    marks=[float(m0)]
    # forward
    m=float(m0)
    while True:
        P=period(m)
        c=m+P
        if c+0.3*P>=n-1: break
        lo=int(round(c-0.25*P)); hi=int(round(c+0.25*P))
        j=lo+int(np.argmax(sm[lo:hi+1]))
        # parabolic refinement
        if 0<j<n-1:
            a,b,cc=sm[j-1],sm[j],sm[j+1]; dd=(a-cc)/(2*(a-2*b+cc)+1e-12)
        else: dd=0
        m=j+dd; marks.append(m)
    # backward
    m=float(m0); back=[]
    while True:
        P=period(m)
        c=m-P
        if c-0.3*P<=1: break
        lo=int(round(c-0.25*P)); hi=int(round(c+0.25*P))
        j=lo+int(np.argmax(sm[lo:hi+1]))
        if 0<j<n-1:
            a,b,cc=sm[j-1],sm[j],sm[j+1]; dd=(a-cc)/(2*(a-2*b+cc)+1e-12)
        else: dd=0
        m=j+dd; back.append(m)
    return np.array(back[::-1]+marks)

def psola_shift(x, sr, marks, r, beta=1.0):
    """Raise pitch by factor r keeping duration and timing.
    1) pitch-preserving TD-PSOLA time-stretch by r (synthesis marks keep the local period,
       analysis marks advance r times more slowly, so grains are repeated);
    2) resample by r (read r stretched samples per output sample): duration restored,
       pitch multiplied by r, vibrato rate unchanged."""
    x=np.asarray(x,dtype=float); n=len(x)
    m=np.asarray(marks,dtype=float)
    P=np.diff(m)
    def period_at(src):
        i=np.searchsorted(m,src)-1
        i=min(max(i,0),len(m)-2)
        return P[i]
    syn=[m[0]*r]
    while True:
        t=syn[-1]
        t2=t+period_at(t/r)
        if t2/r >= m[-1]: break
        syn.append(t2)
    syn=np.array(syn)
    ys=np.zeros(int(np.ceil(syn[-1]+3*P.max()))+4)
    ws=np.zeros_like(ys)
    for t in syn:
        src=t/r
        j=int(np.argmin(np.abs(m-src)))
        left=m[j]-m[j-1] if j>0 else m[1]-m[0]
        right=m[j+1]-m[j] if j<len(m)-1 else m[-1]-m[-2]
        ia=int(np.ceil(beta*left)); ib=int(np.ceil(beta*right))
        u=np.arange(-ia,ib+1)
        c=int(round(m[j]))
        srcidx=c+u
        g=np.zeros(len(u))
        ok=(srcidx>=0)&(srcidx<n)
        g[ok]=x[srcidx[ok]]
        w=np.where(u<0, 0.5+0.5*np.cos(np.pi*np.clip(-u/(beta*left),0,1)), 0.5+0.5*np.cos(np.pi*np.clip(u/(beta*right),0,1)))
        pos=int(round(t-(m[j]-c)))+u
        ok=(pos>=0)&(pos<len(ys))
        ys[pos[ok]]+=g[ok]*w[ok]; ws[pos[ok]]+=w[ok]
    ys=ys/np.maximum(ws,1e-6)
    k=np.arange(n)
    srcpos=r*k
    return sinc_resample(ys, srcpos)

def sinc_resample(ys, srcpos, half=24):
    n=len(ys)
    out=np.zeros(len(srcpos))
    base=np.floor(srcpos).astype(int)
    for d in range(-half+1, half+1):
        idx=base+d
        frac=srcpos-idx
        w=np.sinc(frac)*np.kaiser_win(frac/half)
        ok=(idx>=0)&(idx<n)
        out[ok]+=ys[idx[ok]]*w[ok]
    return out

def np_kaiser(t, beta=8.0):
    t=np.clip(t,-1,1)
    return np.i0(beta*np.sqrt(1-t*t))/np.i0(beta)
np.kaiser_win=np_kaiser
