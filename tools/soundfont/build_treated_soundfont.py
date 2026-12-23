#!/usr/bin/env python3
"""Build the treated GeneralUser GS bank used by Pianoroll from the original file.

usage: build_treated_soundfont.py <original GeneralUser-GS.sf2> <output.sf2>

Steps (all deterministic):
  1. make.py + cfg_v1.json : approved cello v1 (three/two vibrato loops, pitch correction)
  2. soften.py             : approved cello v2 (halved loop volume swing), sha1 91f91607...
  3. buildall.py cfg_low   : remaining cello samples that needed treatment (Cello-F#2 kept original)
  4. buildall.py cfg_vln   : violin
  5. buildall.py cfg_rest  : flute (with reverb-dip fix), oboe E4 (also used by bassoon),
                             piccolo, double bass, viola
  6. addzones.py plan76    : pitch-shifted high-cello zones (keys 76-99) from approved Cello-D#4
  7. atten.py              : gentle high-cello level attenuation (8/13/18/23/27 cB)
Soprano and tenor sax, and every other instrument, are left exactly as in the original.
Requires Python 3 and numpy.
"""
import hashlib, os, shutil, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ORIG_SHA1 = 'a00461dbea40093cb9ca1694de9c0ec7ca5650c1'
V2_SHA1 = '91f91607f4ff23f50a5102ce0d7bb172f12d53bc'
OUT_SHA1 = 'ec8daaf028620ab9597dde5c3de693659df33e75'

HIGH_ATTEN = [
    'Cello+77=8', 'Cello+80=13', 'Cello+83=18', 'Cello+86=23',
    'Cello+89=27', 'Cello+92=27', 'Cello+95=27', 'Cello+98=27',
]

def sha1(p):
    return hashlib.sha1(open(p, 'rb').read()).hexdigest()

def main():
    if len(sys.argv) != 3:
        print(__doc__); sys.exit(2)
    src, dst = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2])
    h = sha1(src)
    if h != ORIG_SHA1:
        sys.exit('input is not the original GeneralUser GS v2.0.3 bank (sha1 %s)' % h)
    tmp = tempfile.mkdtemp(prefix='gu_treated_')
    try:
        shutil.copy(src, os.path.join(tmp, 'GU-orig.sf2'))
        for f in os.listdir(HERE):
            if f.endswith('.py') or f.endswith('.json'):
                shutil.copy(os.path.join(HERE, f), tmp)
        env = dict(os.environ, GU_ORIG=os.path.join(tmp, 'GU-orig.sf2'))
        run = lambda *a: subprocess.run([sys.executable] + list(a), cwd=tmp, env=env, check=True, stdout=subprocess.DEVNULL)
        run('make.py', 'cfg_v1.json', 'v1.sf2')
        run('soften.py', 'v1.sf2', 'v2.sf2')
        if sha1(os.path.join(tmp, 'v2.sf2')) != V2_SHA1:
            sys.exit('approved cello v2 stage did not reproduce the approved bank')
        run('buildall.py', 'cfg_low.json', 'low.sf2', 'v2.sf2')
        run('buildall.py', 'cfg_vln.json', 'vln.sf2', 'low.sf2')
        run('buildall.py', 'cfg_rest.json', 'rest.sf2', 'vln.sf2')
        run('addzones.py', 'rest.sf2', 'high76.sf2', 'plan76.json')
        run('atten.py', 'high76.sf2', 'out.sf2', *HIGH_ATTEN)
        out = os.path.join(tmp, 'out.sf2')
        ho = sha1(out)
        shutil.copyfile(out, dst)
        print('wrote %s sha1 %s%s' % (dst, ho, '' if ho == OUT_SHA1 else ' (differs from the reference build %s)' % OUT_SHA1))
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

if __name__ == '__main__':
    main()

