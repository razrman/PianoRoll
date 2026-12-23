"""Append pitch-shifted cello samples and split the Cello-D#4 key zones.
usage: addzones.py in.sf2 out.sf2 plan.json
plan: {"first": 76, "zones": [{"lo":76,"hi":78,"root":77,"semis":2}, ...]}
New samples are made from Cello-D#4 of the input bank. Existing sample data is kept byte-identical."""
import sys, json, struct, numpy as np
import os; sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'zones.py')).read().split('if __name__')[0])
from shift import shift_looped

src, dst, plan = sys.argv[1], sys.argv[2], json.load(open(sys.argv[3]))
d = open(src,'rb').read()

def chunks(buf, start, end):
    p = start
    while p+8 <= end:
        cid = buf[p:p+4]; sz = struct.unpack('<I', buf[p+4:p+8])[0]
        yield cid, p, p+8, p+8+sz
        p += 8+sz+(sz&1)

top = list(chunks(d, 12, len(d)))
lists = {}
for cid, p, s, e in top:
    if cid == b'LIST':
        lists[d[s:s+4]] = (p, s, e)

def sub(listname):
    p, s, e = lists[listname]
    return {c: (pp, ss, ee) for c, pp, ss, ee in chunks(d, s+4, e)}

sd = sub(b'sdta'); pd = sub(b'pdta')
_, sm_s, sm_e = sd[b'smpl']
pcm = np.frombuffer(d[sm_s:sm_e], dtype='<i2')
d_, phdr, pbag, pgen, inst, ibag, igen, shdr = load(src)
names = [nm(s[0]) for s in shdr]
si = names.index('Cello-D#4')
h = shdr[si]
st, en, ls, le, sr, root = h[1:7]
x = pcm[st:en].astype(float)
f0 = 440*2**((root-69)/12)

new_samples = []  # (name, data int16, loopstart, loopend, root, origpitch, pitchcorr)
for z in plan['zones']:
    r = 2**(z['semis']/12)
    y, a, b, info = shift_looped(x, sr, f0, r, ls-st, le-st)
    # match loop RMS to the source loop
    g = np.sqrt(np.mean(x[ls-st:le-st]**2))/np.sqrt(np.mean(y[a:b]**2))
    y = y*g
    q = np.clip(np.round(y), -32768, 32767).astype('<i2')
    name = 'Cello-D%d' % z['root'] if z['root'] != 75 else 'Cello-x'
    new_samples.append(dict(name=z.get('name', 'Cello+%d' % z['root']), data=q, ls=a, le=b, root=z['root'], corr=h[7], info=info, gain=g))
    print(z, 'period', info['period'], 'repcorr %.3f' % info['corr'], 'gain %.3f' % g, 'len', len(q))

# ---- build new smpl: original samples plus guard, then new samples each followed by 46 guard samples
n_orig = len(pcm)
add = []
pos = n_orig
shdr_new = []
for ns in new_samples:
    data = ns['data']
    L = ns['le']-ns['ls']
    guard = np.array([data[ns['ls'] + k % L] for k in range(46)], dtype='<i2')
    add.append(data); add.append(guard)
    start = pos; end = pos+len(data)
    shdr_new.append((ns['name'], start, end, start+ns['ls'], start+ns['le'], sr, ns['root'], ns['corr']))
    pos = end+46
newpcm = np.concatenate([pcm] + add) if add else pcm

# ---- instruments
inst_names = [nm(i[0]) for i in inst]
target_insts = ['Cello_P', 'Cello_M', 'Cello_F']
first = plan['first']
# rebuild ibag/igen
new_ibag = []
new_igen = []
inst_new = []
sample_index = {ns_i: n_orig_idx for ns_i, n_orig_idx in enumerate(range(len(shdr)-1, len(shdr)-1+len(new_samples)))}
for ii in range(len(inst)-1):
    inst_new.append((inst[ii][0], len(new_ibag)))
    for zi in range(inst[ii][1], inst[ii+1][1]):
        gens = [(op, amt) for op, amt in igen[ibag[zi][0]:ibag[zi+1][0]]]
        gd = dict(gens)
        is_target = inst_names[ii] in target_insts and 53 in gd and names[gd[53]] == 'Cello-D#4'
        if is_target:
            # shrink key range to first-1
            g2 = []
            for op, amt in gens:
                if op == 43:
                    amt = (amt & 0xff) | ((first-1) << 8)
                g2.append((op, amt))
            new_ibag.append((len(new_igen), 0)); new_igen.extend(g2)
            for zi2, z in enumerate(plan['zones']):
                g3 = []
                for op, amt in gens:
                    if op == 43:
                        amt = z['lo'] | (z['hi'] << 8)
                    elif op == 53:
                        amt = len(shdr)-1 + zi2
                    g3.append((op, amt))
                new_ibag.append((len(new_igen), 0)); new_igen.extend(g3)
        else:
            new_ibag.append((len(new_igen), 0)); new_igen.extend(gens)
inst_new.append((inst[-1][0], len(new_ibag)))
new_ibag.append((len(new_igen), 0))

def pack_gens(gs):
    return b''.join(struct.pack('<HH', op, amt) for op, amt in gs)

igen_bytes = pack_gens(new_igen) + struct.pack('<HH', 0, 0)
ibag_bytes = b''.join(struct.pack('<HH', g, m) for g, m in new_ibag)
inst_bytes = b''.join(struct.pack('<20sH', n, b) for n, b in inst_new)

shdr_bytes = b''
for s in shdr[:-1]:
    shdr_bytes += struct.pack('<20sIIIIIBbHH', *s)
for name, s0, e0, l0, l1, srate, rt, corr in shdr_new:
    nb = name.encode('latin1')[:20].ljust(20, b'\0')
    shdr_bytes += struct.pack('<20sIIIIIBbHH', nb, s0, e0, l0, l1, srate, rt, corr, 0, 1)
shdr_bytes += struct.pack('<20sIIIIIBbHH', *shdr[-1])

def chunk(cid, body):
    return cid + struct.pack('<I', len(body)) + body + (b'\0' if len(body) & 1 else b'')

out = bytearray(d[:12])
for cid, p, s, e in top:
    if cid == b'LIST' and d[s:s+4] == b'sdta':
        body = b'sdta' + chunk(b'smpl', newpcm.astype('<i2').tobytes())
        out += chunk(b'LIST', body)
    elif cid == b'LIST' and d[s:s+4] == b'pdta':
        body = bytearray(b'pdta')
        for c, pp, ss, ee in chunks(d, s+4, e):
            raw = d[ss:ee]
            if c == b'inst': raw = inst_bytes
            elif c == b'ibag': raw = ibag_bytes
            elif c == b'igen': raw = igen_bytes
            elif c == b'shdr': raw = shdr_bytes
            body += chunk(c, raw)
        out += chunk(b'LIST', bytes(body))
    else:
        out += d[p:e+(e-s) & 1] if False else d[p:p+8+(e-s)+((e-s)&1)]
struct.pack_into('<I', out, 4, len(out)-8)
open(dst, 'wb').write(out)
print('wrote', dst, len(out))
