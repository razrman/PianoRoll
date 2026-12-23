import sys,array,math
sys.path.insert(0,'.')
from proto import load,nm,smpl_of
def samples(path):
    d,*_=load(path); a,b=smpl_of(d)
    pcm=array.array('h'); pcm.frombytes(d[a:b]); pcm=[v/32768 for v in pcm]
    h=load(path)[7]
    return pcm,{nm(s[0]):s for s in h}
