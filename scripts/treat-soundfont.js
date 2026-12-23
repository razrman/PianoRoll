'use strict';

// Replaces src-tauri/resources/GeneralUser-GS.sf2 (the original GeneralUser GS v2.0.3 bank)
// with the treated bank built by tools/soundfont/build_treated_soundfont.py:
// the approved cello (v2), the remaining cello samples that needed it, violin, flute,
// oboe E4 (also used by bassoon), piccolo, double bass and viola. Sax and all other
// instruments stay exactly as in the original. Does nothing if the file is already treated.

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { spawnSync } = require('child_process');

const SF2 = path.join(__dirname, '..', 'src-tauri', 'resources', 'GeneralUser-GS.sf2');
const SCRIPT = path.join(__dirname, '..', 'tools', 'soundfont', 'build_treated_soundfont.py');
const ORIG_SHA1 = 'a00461dbea40093cb9ca1694de9c0ec7ca5650c1';
const TREATED_SHA1 = 'ec8daaf028620ab9597dde5c3de693659df33e75';

function sha1(file) {
  return crypto.createHash('sha1').update(fs.readFileSync(file)).digest('hex');
}

function findPython() {
  const candidates = process.platform === 'win32'
    ? [['python', []], ['py', ['-3']], ['python3', []]]
    : [['python3', []], ['python', []]];
  for (const [cmd, pre] of candidates) {
    const r = spawnSync(cmd, [...pre, '-c', 'import numpy'], { stdio: 'ignore' });
    if (r.status === 0) return [cmd, pre];
  }
  return null;
}

function main() {
  if (!fs.existsSync(SF2)) {
    console.error('treat-soundfont: ' + SF2 + ' not found; run npm run fetch-soundfont first');
    process.exit(1);
  }
  const h = sha1(SF2);
  if (h === TREATED_SHA1) {
    console.log('SoundFont already treated: ' + SF2);
    return;
  }
  if (h !== ORIG_SHA1) {
    console.error('treat-soundfont: unexpected SoundFont contents (sha1 ' + h + '); delete ' + SF2 + ' and run npm run fetch-soundfont');
    process.exit(1);
  }
  const py = findPython();
  if (!py) {
    console.error('treat-soundfont: needs Python 3 with numpy (pip install numpy) to build the treated SoundFont');
    process.exit(1);
  }
  const tmp = SF2 + '.treated';
  const r = spawnSync(py[0], [...py[1], SCRIPT, SF2, tmp], { stdio: 'inherit' });
  if (r.status !== 0 || !fs.existsSync(tmp) || sha1(tmp) !== TREATED_SHA1) {
    fs.rmSync(tmp, { force: true });
    console.error('treat-soundfont: building the treated SoundFont failed');
    process.exit(1);
  }
  fs.renameSync(tmp, SF2);
  console.log('Treated SoundFont installed: ' + SF2);
}

main();
