'use strict';
// MP3 / MP4 recording helpers: file names, even sizes, frame timing, ffmpeg
// arguments, and the Record button state machine.
const test = require('node:test');
const assert = require('node:assert/strict');
const R = require('../src/recording');

test('default file names come from the song name and the chosen format', () => {
  assert.equal(R.defaultFileName('Maple Leaf Rag.mid', 'video'), 'Maple Leaf Rag.mp4');
  assert.equal(R.defaultFileName('Maple Leaf Rag.midi', 'audio'), 'Maple Leaf Rag.mp3');
  assert.equal(R.extensionFor('audio'), 'mp3');
  assert.equal(R.extensionFor('video'), 'mp4');
});

test('file names drop characters that are not allowed in file names', () => {
  assert.equal(R.safeFileStem('a/b\\c:d*e?f"g<h>i|j.mid'), 'a b c d e f g h i j');
  assert.equal(R.safeFileStem('   '), 'Pianoroll recording');
  assert.equal(R.safeFileStem('...'), 'Pianoroll recording');
  assert.equal(R.safeFileStem(null), 'Pianoroll recording');
  assert.ok(R.safeFileStem('x'.repeat(300)).length <= 120);
});

test('video sizes are rounded down to even numbers for H.264', () => {
  assert.deepEqual(R.evenSize(1321, 859), { width: 1320, height: 858 });
  assert.deepEqual(R.evenSize(1320, 860), { width: 1320, height: 860 });
  assert.deepEqual(R.evenSize(1, 0), { width: 2, height: 2 });
  const s = R.evenSize(2641.7, 1719.2);
  assert.equal(s.width % 2, 0);
  assert.equal(s.height % 2, 0);
});

test('the frame list gives each frame the time until the next, and the last runs to the end', () => {
  const text = R.concatList([{ file: 'f0.jpg', t: 0.02 }, { file: 'f1.jpg', t: 0.5 }, { file: 'f2.jpg', t: 1.0 }], 1.4);
  const lines = text.trim().split('\n');
  assert.equal(lines[0], 'ffconcat version 1.0');
  assert.deepEqual(lines.slice(1), [
    "file 'f0.jpg'", 'duration 0.500000',
    "file 'f1.jpg'", 'duration 0.500000',
    "file 'f2.jpg'", 'duration 0.400000',
    "file 'f2.jpg'",
  ]);
});

test('video ffmpeg arguments make H.264/AAC MP4 with faststart and even size', () => {
  const a = R.ffmpegArgs({ mode: 'video', audioFile: 'a.webm', concatFile: 'f.ffconcat', outFile: 'o.mp4', size: { width: 1321, height: 859 } });
  assert.ok(a.includes('libx264'));
  assert.ok(a.includes('aac'));
  assert.ok(a.includes('+faststart'));
  assert.ok(a.some((x) => x.startsWith('scale=1320:858')));
  assert.equal(a[a.length - 1], 'o.mp4');
});

test('audio ffmpeg arguments make an MP3 with libmp3lame', () => {
  const a = R.ffmpegArgs({ mode: 'audio', audioFile: 'a.webm', outFile: 'o.mp3' });
  assert.ok(a.includes('libmp3lame'));
  assert.ok(a.includes('-vn'));
  assert.ok(!a.includes('libx264'));
  assert.equal(a[a.length - 1], 'o.mp3');
});

test('Record arms and disarms, and Play starts recording only when armed', () => {
  const s = R.createRecordState();
  assert.equal(s.mode, 'video');
  assert.equal(s.armed, false);
  assert.equal(s.playbackStarted(), null);
  assert.equal(s.clickRecord(), 'armed');
  assert.equal(s.clickRecord(), 'disarmed');
  assert.equal(s.playbackStarted(), null);
  s.clickRecord();
  assert.equal(s.playbackStarted(), 'start');
  assert.equal(s.phase, 'recording');
  assert.equal(s.recordedMode, 'video');
});

test('pause and resume keep the same recording; the end finalizes it', () => {
  const s = R.createRecordState();
  s.clickRecord();
  s.playbackStarted();
  assert.equal(s.playbackPaused(), 'pause');
  assert.equal(s.phase, 'paused');
  assert.equal(s.clickRecord(), null, 'cannot disarm while recording');
  assert.equal(s.setMode('audio'), false, 'cannot switch format while recording');
  assert.equal(s.playbackStarted(), 'resume');
  assert.equal(s.phase, 'recording');
  assert.equal(s.playbackEnded(12), 'finalize');
  assert.equal(s.phase, 'finalizing');
  assert.equal(s.setMode('audio'), false, 'cannot switch format while finalizing');
  s.finalized(true);
  assert.equal(s.phase, 'ready');
  assert.equal(s.recordedMode, 'video');
});

test('stopping early discards recordings shorter than 0.2 s', () => {
  const s = R.createRecordState('audio');
  s.clickRecord();
  s.playbackStarted();
  assert.equal(s.recordedMode, 'audio');
  assert.equal(s.playbackEnded(0.1), 'discard');
  assert.equal(s.phase, 'idle');
  s.playbackStarted();
  assert.equal(s.playbackPaused(), 'pause');
  assert.equal(s.playbackEnded(0.5), 'finalize', 'Stop while paused still finalizes');
});

test('a new playback while armed starts a new take; loading a song clears a finished one', () => {
  const s = R.createRecordState();
  s.clickRecord();
  s.playbackStarted();
  s.playbackEnded(5);
  s.finalized(true);
  assert.equal(s.playbackStarted(), 'start');
  s.playbackEnded(5);
  s.finalized(true);
  assert.equal(s.songChanged(), 'clear');
  assert.equal(s.phase, 'idle');
  s.clickRecord(); // disarm
  s.clickRecord(); // arm
  s.playbackStarted();
  s.playbackEnded(5);
  s.finalized(true);
  s.clickRecord(); // disarm
  assert.equal(s.playbackStarted(), 'clear', 'replaying without recording clears the old download');
});

test('the format switch changes mode when not recording', () => {
  const s = R.createRecordState();
  assert.equal(s.setMode('audio'), true);
  assert.equal(s.mode, 'audio');
  assert.equal(s.setMode('other'), false);
  assert.equal(s.setMode('video'), true);
});

// ----- audio/video sync repair -----
function clockSamples(fn, seconds, seg = 0, step = 0.025) {
  const out = [];
  for (let t = 0; t <= seconds + 1e-9; t += step) out.push({ rec: t, ctx: fn(t), seg });
  return out;
}

test('sync: no gaps when the audio clock keeps up with the recorded time', () => {
  assert.deepEqual(R.audioGaps(clockSamples((t) => 12.5 + t, 5)), []);
});

test('sync: a suspended AudioContext at the start is a leading gap at 0', () => {
  const gaps = R.audioGaps(clockSamples((t) => (t < 3 ? 0 : t - 3), 6));
  assert.equal(gaps.length, 1);
  assert.ok(Math.abs(gaps[0].at) < 1e-6, 'gap at ' + gaps[0].at);
  assert.ok(Math.abs(gaps[0].dur - 3) < 0.03, 'gap dur ' + gaps[0].dur);
});

test('sync: a suspend in the middle is placed where the audio stopped', () => {
  const gaps = R.audioGaps(clockSamples((t) => (t < 2 ? t : t < 3 ? 2 : t - 1), 5));
  assert.equal(gaps.length, 1);
  assert.ok(Math.abs(gaps[0].at - 2) < 0.03, 'gap at ' + gaps[0].at);
  assert.ok(Math.abs(gaps[0].dur - 1) < 0.03, 'gap dur ' + gaps[0].dur);
});

test('sync: paused time (new segment, recorded time frozen) is not treated as a gap', () => {
  const a = clockSamples((t) => t, 2, 0);
  const b = clockSamples((t) => 3.5 + t, 2, 2).map((x) => ({ ...x, rec: 2 + x.rec }));
  assert.deepEqual(R.audioGaps([...a, ...b]), []);
});

test('sync: tiny clock jitter is ignored and bad input is safe', () => {
  const s = clockSamples((t) => t, 1).map((x, i) => (i === 10 ? { ...x, ctx: x.ctx - 0.01 } : x));
  assert.deepEqual(R.audioGaps(s), []);
  assert.deepEqual(R.audioGaps(null), []);
  assert.deepEqual(R.audioGaps([null, { rec: 1 }, { rec: NaN, ctx: 1 }]), []);
});

function makeWav(frames, channels = 2, rate = 48000) {
  const data = Buffer.alloc(frames * channels * 2);
  for (let i = 0; i < frames; i++) for (let c = 0; c < channels; c++) data.writeInt16LE(((i % 200) - 100) * 100, (i * channels + c) * 2);
  const h = Buffer.alloc(44);
  h.write('RIFF', 0); h.writeUInt32LE(36 + data.length, 4); h.write('WAVE', 8);
  h.write('fmt ', 12); h.writeUInt32LE(16, 16); h.writeUInt16LE(1, 20); h.writeUInt16LE(channels, 22);
  h.writeUInt32LE(rate, 24); h.writeUInt32LE(rate * channels * 2, 28); h.writeUInt16LE(channels * 2, 32); h.writeUInt16LE(16, 34);
  h.write('data', 36); h.writeUInt32LE(data.length, 40);
  return Buffer.concat([h, data]);
}

test('sync: silence is inserted into a WAV at the gap and the header sizes are updated', () => {
  const wav = makeWav(48000);
  const out = R.insertSilenceWav(wav, [{ at: 0, dur: 3 }]);
  assert.equal(out.length, 44 + 48000 * 4 * 4);
  assert.equal(out.readUInt32LE(4), out.length - 8);
  assert.equal(out.readUInt32LE(40), 48000 * 4 * 4);
  assert.ok(out.subarray(44, 44 + 3 * 48000 * 4).every((b) => b === 0));
  assert.ok(out.subarray(44 + 3 * 48000 * 4).equals(wav.subarray(44)));
  const mid = R.insertSilenceWav(wav, [{ at: 0.5, dur: 1 }]);
  assert.equal(mid.readUInt32LE(40), 2 * 48000 * 4);
  assert.ok(mid.subarray(44, 44 + 24000 * 4).equals(wav.subarray(44, 44 + 24000 * 4)));
  assert.ok(mid.subarray(44 + 24000 * 4, 44 + 72000 * 4).every((b) => b === 0));
  assert.ok(mid.subarray(44 + 72000 * 4).equals(wav.subarray(44 + 24000 * 4)));
  assert.equal(R.insertSilenceWav(wav, []), wav);
});
