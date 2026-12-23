#!/usr/bin/env node
'use strict';

// Downloads GeneralUser-GS.sf2 (v2.0.3, ~32.3 MB, free-to-bundle GM/GS SoundFont2 by S. Christian Collins)
// into src-tauri/resources/GeneralUser-GS.sf2 if not already present.

const fs = require('fs');
const path = require('path');
const https = require('https');

const URL = 'https://github.com/mrbumpy409/GeneralUser-GS/raw/main/GeneralUser-GS.sf2';
const DEST_DIR = path.join(__dirname, '..', 'src-tauri', 'resources');
const DEST = path.join(DEST_DIR, 'GeneralUser-GS.sf2');
const MIN_BYTES = 30 * 1024 * 1024;

function isValidSf2(filePath) {
  try {
    const st = fs.statSync(filePath);
    if (st.size < MIN_BYTES) return false;
    const fd = fs.openSync(filePath, 'r');
    const hdr = Buffer.alloc(12);
    fs.readSync(fd, hdr, 0, 12, 0);
    fs.closeSync(fd);
    return hdr.toString('ascii', 0, 4) === 'RIFF' && hdr.toString('ascii', 8, 12) === 'sfbk';
  } catch {
    return false;
  }
}

function download(url, destPath, redirects = 5) {
  return new Promise((resolve, reject) => {
    if (redirects <= 0) return reject(new Error('Too many redirects'));
    https.get(url, { headers: { 'User-Agent': 'Pianoroll-Soundfont-Fetcher/1.0' } }, (res) => {
      if (res.statusCode >= 300 && res.statusCode < 400 && res.headers.location) {
        res.resume();
        return resolve(download(res.headers.location, destPath, redirects - 1));
      }
      if (res.statusCode !== 200) {
        res.resume();
        return reject(new Error('HTTP ' + res.statusCode + ' fetching ' + url));
      }
      const tmp = destPath + '.tmp';
      const out = fs.createWriteStream(tmp);
      let bytes = 0;
      res.on('data', (chunk) => { bytes += chunk.length; });
      res.pipe(out);
      out.on('finish', () => {
        out.close(() => {
          if (!isValidSf2(tmp)) {
            fs.rmSync(tmp, { force: true });
            return reject(new Error('Downloaded file failed SF2 header/size check (' + bytes + ' bytes)'));
          }
          fs.renameSync(tmp, destPath);
          resolve(bytes);
        });
      });
      out.on('error', (err) => {
        fs.rmSync(tmp, { force: true });
        reject(err);
      });
    }).on('error', reject);
  });
}

(async () => {
  fs.mkdirSync(DEST_DIR, { recursive: true });
  if (isValidSf2(DEST)) {
    const mb = (fs.statSync(DEST).size / (1024 * 1024)).toFixed(1);
    console.log('SoundFont ready: ' + DEST + ' (' + mb + ' MB)');
    return;
  }
  console.log('Downloading GeneralUser-GS.sf2 (~32 MB)...');
  const bytes = await download(URL, DEST);
  console.log('Saved ' + DEST + ' (' + (bytes / (1024 * 1024)).toFixed(1) + ' MB)');
})().catch((err) => {
  console.error('fetch-soundfont failed:', err.message || err);
  process.exit(1);
});
