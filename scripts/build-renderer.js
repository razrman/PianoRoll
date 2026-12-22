#!/usr/bin/env node
'use strict';
const esbuild = require('esbuild');
const fs = require('fs');
const path = require('path');

const root = path.join(__dirname, '..');
const outDir = path.join(root, 'dist-web');
fs.mkdirSync(outDir, { recursive: true });

esbuild.buildSync({
  entryPoints: [path.join(root, 'renderer', 'app.js')],
  bundle: true,
  format: 'iife',
  target: ['safari15', 'chrome110'],
  outfile: path.join(outDir, 'app.js'),
  logLevel: 'info',
});

fs.copyFileSync(path.join(root, 'renderer', 'index.html'), path.join(outDir, 'index.html'));
fs.copyFileSync(path.join(root, 'renderer', 'styles.css'), path.join(outDir, 'styles.css'));
console.log('Built dist-web/');
