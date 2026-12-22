#!/usr/bin/env node
'use strict';
const fs = require('fs');
const path = require('path');
const { execSync } = require('child_process');

const src = require('ffmpeg-static');
if (!src || !fs.existsSync(src)) {
  throw new Error('ffmpeg-static binary not found for this platform.');
}

let triple = '';
try {
  triple = execSync('rustc --print host-tuple', { encoding: 'utf8' }).trim();
} catch {
  const info = execSync('rustc -vV', { encoding: 'utf8' });
  const m = info.match(/host:s*(S+)/);
  if (m) triple = m[1];
}
if (!triple) throw new Error('Could not determine rustc host target triple.');
const ext = process.platform === 'win32' ? '.exe' : '';

const destDir = path.join(__dirname, '..', 'src-tauri', 'binaries');
fs.mkdirSync(destDir, { recursive: true });
const dest = path.join(destDir, 'ffmpeg-' + triple + ext);

fs.copyFileSync(src, dest);
if (process.platform !== 'win32') {
  fs.chmodSync(dest, 0o755);
}
const mb = (fs.statSync(dest).size / (1024 * 1024)).toFixed(1);
console.log('Prepared FFmpeg sidecar: ' + dest + ' (' + mb + ' MB)');
