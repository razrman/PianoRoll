import math,sys
sys.path.insert(0,'.')
from proto import lp_butter4

def movavg_circ(v, half):
    n=len(v); half=min(half, n//2-1) if n>3 else 0
    if half<=0: return list(v)
    ext=v[-half:]+list(v)+v[:half]
    cs=[0.0]*(len(ext)+1)
    for i,x in enumerate(ext): cs[i+1]=cs[i]+x
    out=[]
    for i in range(n):
        c=i+half
        a=c-half; b=c+half+1
        out.append((cs[b]-cs[a])/(b-a))
    return out

def movrms_circ(x, W):
    n=len(x); h=min(W//2, n//2-1) if n>3 else 0
    ext=x[-h:]+list(x)+x[:h]
    cs=[0.0]*(len(ext)+1)
    for i,v in enumerate(ext): cs[i+1]=cs[i]+v*v
    out=[]
    for i in range(n):
        c=i+h
        a=max(0,c-h); b=min(len(ext),c+h+1)
        out.append(math.sqrt((cs[b]-cs[a])/(b-a)+1e-18))
    return out

def lp0_circ(x, sr, fc):
    n=len(x); pad=min(n, int(0.05*sr)+64)
    ext=x[-pad:]+list(x)+x[:pad]
    y=lp_butter4(ext,sr,fc)
    y=lp_butter4(y[::-1],sr,fc)[::-1]
    return y[pad:pad+n]

def median(v):
    s=sorted(v); return s[len(s)//2]

def even_slow(y, sr, W_sec=0.25, amt=1.0, br=1.0, split=2500.0, gmax_db=9.0):
    n=len(y)
    W=int(W_sec*sr)
    e=movrms_circ(y,W)
    e=movavg_circ(e,W//2)
    tgt=median(e)
    g=[(tgt/max(v,1e-9))**amt for v in e]
    lim=10**(gmax_db/20)
    g=[max(1/lim,min(lim,v)) for v in g]
    z=[v*gg for v,gg in zip(y,g)]
    if br>0:
        low=lp0_circ(z,sr,split)
        high=[a-b for a,b in zip(z,low)]
        el=movavg_circ(movrms_circ(low,W),W//2)
        eh=movavg_circ(movrms_circ(high,W),W//2)
        ratio=[h/(l+1e-12) for h,l in zip(eh,el)]
        rt=median(ratio)
        gh=[(rt/max(r,1e-9))**br for r in ratio]
        limh=10**(12/20)
        gh=[max(1/limh,min(limh,v)) for v in gh]
        gh=movavg_circ(gh,W//4)
        z=[l+h*gg for l,h,gg in zip(low,high,gh)]
    k=math.sqrt(sum(v*v for v in y)/max(1e-18,sum(v*v for v in z)))
    return [v*k for v in z]
