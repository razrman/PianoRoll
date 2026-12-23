'use strict';
// Pure helpers shared by the recording UI (renderer) and the MP3/MP4 writer
// (main process), plus the unit tests. No Electron or DOM dependencies.

const MIN_RECORDING_SEC = 0.2;

// safeFileStem turns a song name into a safe default file name (no extension).
function safeFileStem(name) {
  let s = String(name == null ? '' : name);
  s = s.replace(/\.(mid|midi|kar|smf)$/i, '');
  s = s.replace(/[\\/:*?"<>|\u0000-\u001f]/g, ' ');
  s = s.replace(/\s+/g, ' ').trim();
  s = s.replace(/^[.\s]+|[.\s]+$/g, '');
  if (s.length > 120) s = s.slice(0, 120).trim();
  return s || 'Pianoroll recording';
}

function extensionFor(mode) { return mode === 'audio' ? 'mp3' : 'mp4'; }

function defaultFileName(songName, mode) { return safeFileStem(songName) + '.' + extensionFor(mode); }

// evenSize rounds a capture size down to even width and height (H.264 4:2:0 needs even sizes).
function evenSize(width, height) {
  const w = Math.max(2, Math.floor(Number(width) || 0) & ~1);
  const h = Math.max(2, Math.floor(Number(height) || 0) & ~1);
  return { width: w, height: h };
}

function formatClock(sec) {
  const s = Math.max(0, Math.floor(sec || 0));
  return Math.floor(s / 60) + ':' + String(s % 60).padStart(2, '0');
}

// concatList builds an ffconcat file for captured frames [{ file, t }] (t = recorded
// seconds at capture). Each frame lasts until the next one; the last lasts until
// endSec. Frames are de-duplicated when two share a timestamp.
function concatList(frames, endSec) {
  const lines = ['ffconcat version 1.0'];
  const list = frames.filter((f, i) => i === 0 || f.t > frames[i - 1].t);
  for (let i = 0; i < list.length; i++) {
    const start = i === 0 ? 0 : list[i].t;
    const end = i + 1 < list.length ? list[i + 1].t : Math.max(endSec, start + 1 / 60);
    const dur = Math.max(0.001, end - start);
    lines.push("file '" + String(list[i].file).replace(/'/g, "'\\''") + "'");
    lines.push('duration ' + dur.toFixed(6));
  }
  if (list.length) lines.push("file '" + String(list[list.length - 1].file).replace(/'/g, "'\\''") + "'");
  return lines.join('\n') + '\n';
}

// ffmpegArgs returns the ffmpeg arguments that turn a finished capture into the output file.
function ffmpegArgs(opts) {
  const { mode, audioFile, concatFile, outFile, size } = opts;
  if (mode === 'audio') {
    return ['-hide_banner', '-nostdin', '-y', '-i', audioFile, '-vn', '-c:a', 'libmp3lame', '-b:a', '192k', '-id3v2_version', '3', outFile];
  }
  const { width, height } = evenSize(size.width, size.height);
  return ['-hide_banner', '-nostdin', '-y',
    '-f', 'concat', '-safe', '0', '-i', concatFile,
    '-i', audioFile,
    '-vf', 'scale=' + width + ':' + height + ':flags=lanczos,crop=trunc(iw/2)*2:trunc(ih/2)*2,fps=30,format=yuv420p',
    '-c:v', 'libx264', '-preset', 'veryfast', '-crf', '20', '-profile:v', 'high',
    '-c:a', 'aac', '-b:a', '192k', '-ar', '48000',
    '-af', 'apad', '-shortest',
    '-movflags', '+faststart',
    outFile];
}


// Audio/video sync repair.
//
// While the AudioContext is suspended, MediaRecorder receives no samples and the
// suspended time is missing from the recorded audio, so later sound moves
// earlier than the picture. The renderer samples two clocks while recording:
// the recorded time (wall clock minus pauses) and the AudioContext time. When
// the context clock falls behind, that span was dropped. audioGaps turns the
// samples into the missing spans [{ at, dur }] (at = seconds in the recorded
// audio where the silence belongs). Samples: [{ rec, ctx, seg }], seg changes on
// every pause/resume so paused time (which MediaRecorder also leaves out, on
// purpose) is never counted.
const GAP_MIN_SEC = 0.015;

function audioGaps(samples, minGap = GAP_MIN_SEC) {
  const gaps = [];
  if (!Array.isArray(samples)) return gaps;
  let prev = null;
  let pos = 0; // seconds of audio captured so far
  let deficit = 0; // recorded time minus captured audio time, cumulative
  let placed = 0; // silence already scheduled
  for (const s of samples) {
    if (!s || !Number.isFinite(s.rec) || !Number.isFinite(s.ctx)) { prev = null; continue; }
    if (prev && s.seg === prev.seg) {
      const dRec = s.rec - prev.rec;
      const dCtx = Math.max(0, s.ctx - prev.ctx);
      if (dRec > 0) {
        deficit += dRec - dCtx;
        pos += dCtx;
        // Insert once the missing time grows past minGap, so clock jitter
        // (a few ms) never adds silence, but many tiny stalls still add up.
        if (deficit - placed >= minGap) {
          const dur = deficit - placed;
          const last = gaps[gaps.length - 1];
          if (last && Math.abs(last.at - pos) < 0.002) last.dur += dur;
          else gaps.push({ at: pos, dur });
          placed += dur;
        }
      }
    }
    prev = s;
  }
  return gaps;
}

// insertSilenceWav inserts silent spans into a 16-bit PCM WAV file (Buffer).
// gaps: [{ at, dur }] in seconds of the audio timeline (before insertion).
function insertSilenceWav(wav, gaps) {
  if (!gaps || !gaps.length) return wav;
  if (wav.toString('ascii', 0, 4) !== 'RIFF' || wav.toString('ascii', 8, 12) !== 'WAVE') throw new Error('not a WAV file');
  let pos = 12, fmt = null, dataOff = -1, dataLen = 0;
  while (pos + 8 <= wav.length) {
    const id = wav.toString('ascii', pos, pos + 4);
    const len = wav.readUInt32LE(pos + 4);
    if (id === 'fmt ') fmt = { channels: wav.readUInt16LE(pos + 10), rate: wav.readUInt32LE(pos + 12), bits: wav.readUInt16LE(pos + 22) };
    if (id === 'data') { dataOff = pos + 8; dataLen = Math.min(len, wav.length - dataOff); break; }
    pos += 8 + len + (len & 1);
  }
  if (!fmt || dataOff < 0 || fmt.bits !== 16) throw new Error('unsupported WAV format');
  const frame = fmt.channels * 2;
  const frames = Math.floor(dataLen / frame);
  const sorted = gaps.slice().sort((a, b) => a.at - b.at);
  const parts = [wav.subarray(0, dataOff)];
  let cursor = 0;
  for (const g of sorted) {
    const at = Math.max(cursor, Math.min(frames, Math.round(g.at * fmt.rate)));
    const n = Math.max(0, Math.round(g.dur * fmt.rate));
    parts.push(wav.subarray(dataOff + cursor * frame, dataOff + at * frame));
    parts.push(Buffer.alloc(n * frame));
    cursor = at;
  }
  parts.push(wav.subarray(dataOff + cursor * frame, dataOff + frames * frame));
  const body = Buffer.concat(parts.slice(1));
  const head = Buffer.from(wav.subarray(0, dataOff));
  head.writeUInt32LE(body.length, dataOff - 4);
  const out = Buffer.concat([head, body, wav.subarray(dataOff + dataLen)]);
  out.writeUInt32LE(out.length - 8, 4);
  return out;
}

// createRecordState is the small state machine behind the Record button.
// armed: whether the Record button is on (the next Play records).
// phase: idle | recording | paused | finalizing | ready
function createRecordState(initialMode = 'video') {
  let armed = false;
  let phase = 'idle';
  let mode = initialMode === 'audio' ? 'audio' : 'video';
  let recordedMode = null;
  const busy = () => phase === 'recording' || phase === 'paused' || phase === 'finalizing';
  return {
    get armed() { return armed; },
    get phase() { return phase; },
    get mode() { return mode; },
    get recordedMode() { return recordedMode; },
    get busy() { return busy(); },
    get ready() { return phase === 'ready'; },
    // clickRecord arms or disarms. Ignored while a recording is running or finalizing.
    clickRecord() {
      if (busy()) return null;
      armed = !armed;
      return armed ? 'armed' : 'disarmed';
    },
    setMode(m) {
      if (busy() || (m !== 'audio' && m !== 'video')) return false;
      mode = m;
      return true;
    },
    // playbackStarted: Play starts a song from the beginning or after Stop.
    // Returns 'start' when a new recording begins (the caller clears any old file).
    playbackStarted() {
      if (phase === 'paused') { phase = 'recording'; return 'resume'; }
      if (!armed) { if (phase === 'ready') { phase = 'idle'; return 'clear'; } return null; }
      phase = 'recording';
      recordedMode = mode;
      return 'start';
    },
    playbackResumed() {
      if (phase === 'paused') { phase = 'recording'; return 'resume'; }
      return null;
    },
    playbackPaused() {
      if (phase === 'recording') { phase = 'paused'; return 'pause'; }
      return null;
    },
    // playbackEnded: natural end or Stop. Returns 'finalize' or 'discard'.
    playbackEnded(recordedSec) {
      if (phase !== 'recording' && phase !== 'paused') return null;
      if (!(recordedSec >= MIN_RECORDING_SEC)) { phase = 'idle'; return 'discard'; }
      phase = 'finalizing';
      return 'finalize';
    },
    finalized(ok) {
      if (phase !== 'finalizing') return;
      phase = ok ? 'ready' : 'idle';
    },
    // songChanged: loading another MIDI file clears a finished recording.
    songChanged() {
      if (busy()) return null;
      if (phase === 'ready') { phase = 'idle'; return 'clear'; }
      return null;
    },
  };
}

const api = { MIN_RECORDING_SEC, safeFileStem, extensionFor, defaultFileName, evenSize, formatClock, concatList, ffmpegArgs, createRecordState, audioGaps, insertSilenceWav, GAP_MIN_SEC };
if (typeof module !== 'undefined' && module.exports) module.exports = api;
