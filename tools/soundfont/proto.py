import sys,struct,array,math,cmath
import os; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from zones import load, nm
def smpl_of(d):
    p=12
    while p+8<=len(d):
        cid=d[p:p+4]; sz=struct.unpack('<I',d[p+4:p+8])[0]
        if cid==b'LIST':
            q=p+12
            while q+8<=p+8+sz:
                c2=d[q:q+4]; s2=struct.unpack('<I',d[q+4:q+8])[0]
                if c2==b'smpl': return (q+8,q+8+s2)
                q+=8+s2+(s2&1)
        p+=8+sz+(sz&1)
def fft(a, inv=False):
    n=len(a)
    if n==1: return a
    if n&(n-1): raise ValueError('pow2')
    ev=fft(a[0::2],inv); od=fft(a[1::2],inv)
    out=[0]*n
    s=-1 if not inv else 1
    for k in range(n//2):
        t=cmath.exp(s*2j*math.pi*k/n)*od[k]
        out[k]=ev[k]+t; out[k+n//2]=ev[k]-t
    if inv:
        out=[v/2 for v in out]
    return out

def lp_butter4(x, sr, fc):
    # two biquad lowpass sections (Q 0.5412, 1.3066)
    y=list(x)
    for Q in (0.54119610, 1.30656296):
        w=2*math.pi*fc/sr; c=math.cos(w); s=math.sin(w); al=s/(2*Q)
        b0=(1-c)/2; b1=1-c; b2=(1-c)/2; a0=1+al; a1=-2*c; a2=1-al
        b0/=a0;b1/=a0;b2/=a0;a1/=a0;a2/=a0
        out=[];x1=x2=y1=y2=0.0
        for v in y:
            o=b0*v+b1*x1+b2*x2-a1*y1-a2*y2
            x2=x1;x1=v;y2=y1;y1=o;out.append(o)
        y=out
    return y

def bands(x, sr, edges):
    # periodic-ish: caller passes extended signal; returns list of band signals
    lps=[lp_butter4(x,sr,fc) for fc in edges]
    res=[lps[0]]
    for i in range(1,len(lps)): res.append([a-b for a,b in zip(lps[i],lps[i-1])])
    res.append([a-b for a,b in zip(x,lps[-1])])
    return res

def env_db(x, W, L=None, periodic=False):
    out=[]
    n=L if L else len(x)
    for i in range(0,n,W):
        if periodic:
            seg=[x[(i+k)%n] for k in range(W)]
        else:
            seg=x[i:i+W]
        out.append(10*math.log10(sum(v*v for v in seg)/max(1,len(seg))+1e-16))
    return out

def smooth_circ(g, half):
    n=len(g); out=[]
    for k in range(n):
        out.append(sum(g[(k+j)%n] for j in range(-half,half+1))/(2*half+1))
    return out

def band_gains(loop, sr, root, edges, strength=1.0):
    L=len(loop)
    ext=loop*5
    bs=bands(ext,sr,edges)
    f0=440*2**((root-69)/12)
    win=max(int(0.015*sr), int(3*sr/f0))
    gains=[]
    for b in bs:
        mid=b[2*L:3*L]
        # envelope per sample via moving RMS on periodic extension
        bext=b[L:4*L]
        env=[]
        # compute rms in window centered
        sq=[v*v for v in bext]
        csum=[0.0]
        for v in sq: csum.append(csum[-1]+v)
        half=win//2
        for k in range(L):
            c=k+L
            a=max(0,c-half); z=min(len(sq),c+half)
            env.append(math.sqrt((csum[z]-csum[a])/(z-a)+1e-18))
        srt=sorted(env); tgt=srt[len(srt)//2]
        g=[(tgt/e)**strength for e in env]
        g=smooth_circ(g, max(1,int(0.005*sr)))
        gains.append(g)
    return bs, gains

def apply_band(pcm, st, en, ls, le, sr, root, edges, strength=1.0):
    L=le-ls
    loop=[pcm[k]/32768 for k in range(ls,le)]
    bs,gains=band_gains(loop,sr,root,edges,strength)
    # process region from st to en using periodic bands computed on extended region
    # Build extended segment covering st..en with loop periodicity for filtering context
    seg=[pcm[k]/32768 for k in range(st,en)]
    # periodic extension before st and after en using loop
    pre=[]
    need=2*L
    for k in range(need,0,-1):
        pre.append(loop[(ls-st-k)%L] if st-k < ls else pcm[st-k]/32768)
    post=[loop[(en-ls+k)%L] for k in range(need)]
    ext=pre+seg+post
    bsext=bands(ext,sr,edges)
    out=[0.0]*len(seg)
    for b,g in zip(bsext,gains):
        mid=b[need:need+len(seg)]
        for i in range(len(seg)):
            k=st+i
            if k<ls:
                # crossfade gain to 1 over 30ms before loop start
                x=min(ls-st,int(0.03*sr))
                dist=ls-k
                if dist>x: gg=1.0
                else:
                    a=dist/(x+1)
                    gg=(1-a)*g[0]+a
            else:
                gg=g[(k-ls)%L]
            out[i]+=mid[i]*gg
    return out
