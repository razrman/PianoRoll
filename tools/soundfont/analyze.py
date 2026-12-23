import sys,math,json
import numpy as np
sys.path.insert(0,'.')
from simx import samples

def load(path,name):
    pcm,H=samples(path); s=H[name]
    st,en,ls,le,sr,root=s[1:7]
    return np.array(pcm),s

def pitch_at(x,c,sr,f0,K=6,Wper=6):
    P=sr/f0; W=int(Wper*P)
    a=c-(W+int(K*P))//2
    if a<0 or a+W+int(K*P*1.08)+2>len(x): return None
    lo=int(K*P*0.94); hi=int(K*P*1.06)+1
    r=[]
    for l in range(lo,hi):
        p=x[a:a+W]; q=x[a+l:a+l+W]
        r.append(np.dot(p,q)/math.sqrt(np.dot(p,p)*np.dot(q,q)+1e-20))
    r=np.array(r); j=int(np.argmax(r))
    if j in (0,len(r)-1) or r[j]<0.6: return None
    y0,y1,y2=r[j-1:j+2]; o=0.5*(y0-y2)/(y0-2*y1+y2)
    return 1200*math.log2((sr*K/(lo+j+o))/f0)

def track(x,sr,f0,hop_s=0.008,win=0.0125):
    hop=int(hop_s*sr); out=[]
    for k in range(0,len(x)-hop,hop):
        c=k+hop//2; w=int(win*sr); e=x[max(0,c-w):c+w]
        rms=math.sqrt(float(np.mean(e*e)))
        out.append((c/sr, rms, pitch_at(x,c,sr,f0)))
    return out

def held(pcm,s,secs=3.0,nrep_tail=True):
    st,en,ls,le,sr,root=s[1:7]
    x=pcm[st:en]; L=le-ls
    out=list(x[:le-st])
    loop=list(x[ls-st:le-st])
    while len(out)<secs*sr: out+=loop
    return np.array(out[:int(secs*sr)]),sr
