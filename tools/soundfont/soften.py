# version 2: gently reduce volume dips inside the new loop (partial evening), harmonic balance kept.
import sys,json,math
import numpy as np
sys.path.insert(0,'.')
from simx import samples
from build3 import write_sf2
from even_slow import even_slow
AMT=float(sys.argv[3]) if len(sys.argv)>3 else 0.5
src=sys.argv[1]; dst=sys.argv[2]
pcm,H=samples(src)
repl={}
for name in ['Cello-D#4','Cello-E3','Cello-F3','Cello-A3','Cello-B3']:
    s=H[name]; st,en,ls,le,sr,root=s[1:7]
    x=np.array(pcm[st:en])
    a=ls-st; b=le-st; L=b-a
    loop=list(x[a:b])
    ev=even_slow(loop,sr,0.035,AMT,AMT*0.6)
    ev=np.array(ev)
    # blend: first/last 8 ms of loop unchanged-to-evened? keep loop periodic: even_slow is circular, fine.
    data=np.concatenate([x[:a],ev])
    repl[name]=dict(data=data,loop_start=a,loop_end=b,guard=46)
write_sf2(src,dst,repl)
print('wrote',dst,'amt',AMT)
