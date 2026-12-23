# Build three-vibrato cello loops from GU-orig.sf2.
# usage: build3.py out.sf2 [--soft]
import sys,struct,array,math,json
import numpy as np
sys.path.insert(0,'.')
from simx import samples
from proto import load,nm,smpl_of

def catmull(x,pos):
    i=np.floor(pos).astype(int); f=pos-i
    i0=np.clip(i-1,0,len(x)-1); i1=np.clip(i,0,len(x)-1); i2=np.clip(i+1,0,len(x)-1); i3=np.clip(i+2,0,len(x)-1)
    p0,p1,p2,p3=x[i0],x[i1],x[i2],x[i3]
    return 0.5*((2*p1)+(-p0+p2)*f+(2*p0-5*p1+4*p2-p3)*f*f+(-p0+3*p1-3*p2+p3)*f**3)

def smoothstep(u):
    u=np.clip(u,0,1); return u*u*(3-2*u)

def correction_curve(n,sr,blend0,blend1,shift,cycle_corr=None,a=None,b=None):
    """cents added at each source sample. 0 before blend0, smooth to `shift` by blend1,
    constant `shift` after. Optional slow per-cycle offsets inside the loop (periodic in loop)."""
    t=np.arange(n)/sr
    c=shift*smoothstep((t-blend0)/(blend1-blend0))
    if cycle_corr is not None:
        # cycle_corr: array of cents offsets defined over loop [a,b), applied with periodic smoothing;
        # faded in over the blend so it is fully present from loop start.
        L=b-a
        cc=np.zeros(n)
        idx=np.arange(n)
        inside=(idx>=a)
        cc[inside]=cycle_corr[(idx[inside]-a)%L]
        # before loop start, use value at loop end side? keep zero before blend
        cc=cc*smoothstep((t-blend0)/(blend1-blend0))
        c=c+cc
    return c

def resample_curve(x,c):
    """variable-rate resampling: output advances through source at 2^(c/1200).
    Returns y, and u_of_s mapping source index -> output index (float)."""
    r=2**(c/1200)
    # output time increment per source sample = 1/r
    u=np.concatenate([[0.0],np.cumsum(1.0/r[:-1])])
    n_out=int(np.floor(u[-1]))+1
    uo=np.arange(n_out)
    s_of_u=np.interp(uo,u,np.arange(len(x)))
    y=catmull(x,s_of_u)
    return y,u

def write_sf2(src,dst,repl):
    """repl: name -> dict(data=float array new sample from 0..end (includes original pre-loop audio processed),
       loop_start, loop_end (indices into data), tail guard count)"""
    d,*_=load(src); s0,s1=smpl_of(d)
    pcm=array.array('h'); pcm.frombytes(d[s0:s1])
    hdrs=load(src)[7]
    new=array.array('h'); newhdr={}
    cursor=0
    for i,s in enumerate(hdrs[:-1]):
        st=s[1]
        if st>cursor: new.extend(pcm[cursor:st])
        nst=len(new)
        name=nm(s[0])
        if name in repl:
            R=repl[name]
            q=np.clip(np.round(R['data']*32767),-32768,32767).astype(int)
            new.extend(array.array('h',q.tolist()))
            ls=nst+R['loop_start']; le=nst+R['loop_end']
            # guard: continuation = loop start
            L=R['loop_end']-R['loop_start']
            for k in range(R.get('guard',46)):
                new.append(int(q[R['loop_start']+k%L]))
            newhdr[i]=(nst,len(new),ls,le)
        else:
            new.extend(pcm[s[1]:s[2]])
            off=nst-s[1]
            newhdr[i]=(nst,nst+(s[2]-s[1]),s[3]+off,s[4]+off)
        cursor=s[2]
    if len(pcm)>cursor: new.extend(pcm[cursor:])
    eos=len(new); newhdr[len(hdrs)-1]=(eos,eos,eos,eos)
    def u32(v): return struct.pack('<I',v)
    p=12; body=bytearray()
    while p+8<=len(d):
        cid=d[p:p+4]; sz=struct.unpack('<I',d[p+4:p+8])[0]
        chunk=bytearray(d[p:p+8+sz+(sz&1)])
        if cid==b'LIST' and d[p+8:p+12]==b'sdta':
            sm=new.tobytes()
            inner=b'smpl'+u32(len(sm))+sm+(b'\0' if len(sm)&1 else b'')
            chunk=bytearray(b'LIST'+u32(4+len(inner))+b'sdta'+inner)
        elif cid==b'LIST' and d[p+8:p+12]==b'pdta':
            c=bytearray(chunk); q=12
            while q+8<=len(c):
                c2=bytes(c[q:q+4]); s2=struct.unpack('<I',c[q+4:q+8])[0]
                if c2==b'shdr':
                    base=q+8
                    for i in range(len(hdrs)):
                        a,b_,c_,d_=newhdr[i]
                        struct.pack_into('<IIII',c,base+i*46+20,a,b_,c_,d_)
                    break
                q+=8+s2+(s2&1)
            chunk=c
        body+=chunk
        p+=8+sz+(sz&1)
    open(dst,'wb').write(bytearray(b'RIFF'+u32(4+len(body))+b'sfbk'+body))
