// Pianoroll Tauri v2 frontend: UI, 88-key canvas, animated pedals, and IPC to Rust audio/recorder.
// Zero WebAudio: all MIDI scheduling, SoundFont2 synthesis, and audio clock live in Rust.
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import * as R from '../src/recording.js';
import { GM_INSTRUMENTS } from '../src/instruments.js';

const LOW_KEY = 21; // A0
const HIGH_KEY = 108; // C8
const KEY_COUNT = HIGH_KEY - LOW_KEY + 1; // 88
const WORLD = { minPxcor: 0, maxPxcor: KEY_COUNT - 1, minPycor: 0, maxPycor: 68 };
const FROM_FILE = 'from file';
const DRUM_KIT = 'STANDARD DRUM KIT';

const TRACK_COLORS = [15, 25, 45, 65, 85, 105, 115, 125, 135, 55, 75, 95];
const TRACK_COLOR_NAMES = ['red', 'orange', 'yellow', 'lime', 'cyan', 'blue', 'violet', 'magenta', 'pink', 'green', 'turquoise', 'sky'];
const NETLOGO_RGB = {
  15: [215, 50, 41], 25: [241, 106, 21], 45: [237, 237, 49], 55: [89, 176, 60], 65: [44, 209, 59],
  75: [29, 159, 120], 85: [84, 196, 196], 95: [45, 141, 190], 105: [52, 93, 169], 115: [124, 80, 164],
  125: [167, 27, 106], 135: [224, 127, 150],
};

function trackColor(t) { return TRACK_COLORS[((t % TRACK_COLORS.length) + TRACK_COLORS.length) % TRACK_COLORS.length]; }
function trackColorName(t) { return TRACK_COLOR_NAMES[((t % TRACK_COLOR_NAMES.length) + TRACK_COLOR_NAMES.length) % TRACK_COLOR_NAMES.length]; }
function blackKey(pitch) { const n = ((pitch % 12) + 12) % 12; return n === 1 || n === 3 || n === 6 || n === 8 || n === 10; }

const $ = (id) => document.getElementById(id);

const state = {
  song: null,
  songName: '',
  songEnd: 0,
  songTime: 0,
  running: false,
  atEnd: false,
  recordedSec: 0,
  lookAhead: 5.0,
  instrument: FROM_FILE,
  trackOverrides: new Array(64).fill(FROM_FILE),
  reverb: true,
  reverbLevel: 30,
  vibrato: true,
  vibratoDepth: 50,
  doneIndex: 0,
};

let groups = [];
const pressed = new Map(); // pointerId -> pitch
let pollInFlight = false;
let wasRunning = false;

function status(msg, info = false) {
  const el = $('status');
  el.textContent = msg;
  el.className = 'status show' + (info ? ' info' : '');
  clearTimeout(status.t);
  status.t = setTimeout(() => { el.className = 'status'; }, 4000);
}

function fillSelect(sel, items, value) {
  sel.innerHTML = '';
  for (const it of items) {
    const o = document.createElement('option');
    o.value = typeof it === 'string' ? it : it.value;
    o.textContent = typeof it === 'string' ? it : it.label;
    sel.appendChild(o);
  }
  if (value != null) sel.value = value;
}

function clock(sec) {
  const s = Math.max(0, Math.floor(sec));
  return Math.floor(s / 60) + ':' + String(s % 60).padStart(2, '0');
}

function programIndex(name) {
  if (!name || name === FROM_FILE) return null;
  const idx = GM_INSTRUMENTS.indexOf(name);
  return idx >= 0 ? idx : null;
}

function keyInstrument() {
  const idx = programIndex(state.instrument);
  return idx == null ? 0 : idx;
}

function trackVoice(track, channel, fileName) {
  if (track >= 0 && track < state.trackOverrides.length && state.trackOverrides[track] !== FROM_FILE) {
    return state.trackOverrides[track];
  }
  if (state.instrument !== FROM_FILE) return state.instrument;
  if (channel === 9) return DRUM_KIT;
  return fileName || 'ACOUSTIC GRAND PIANO';
}

function refreshTracks() {
  const song = state.song;
  const trackSel = $('track');
  const keep = trackSel.value;
  const rows = [];
  if (song && song.tracks) {
    for (const t of song.tracks) {
      if (t.note_count <= 0) continue;
      let label = 'T' + t.track + ' ' + t.file_instrument;
      for (const p of t.pedals || []) label += '  [' + p + ']';
      rows.push({ track: t.track, label });
    }
    if (rows.length === 1) rows[0].label += ' (only track)';
  }
  fillSelect(
    trackSel,
    rows.length ? rows.map((r) => ({ value: String(r.track), label: r.label })) : [{ value: '-1', label: '(no tracks)' }],
  );
  if ([...trackSel.options].some((o) => o.value === keep)) trackSel.value = keep;
  showTrackOverride();

  const list = $('tracks');
  list.innerHTML = '';
  if (!song || !rows.length) {
    list.textContent = song ? '(no notes)' : '(no song)';
    return;
  }
  for (const t of song.tracks) {
    if (t.note_count <= 0) continue;
    const used = trackVoice(t.track, t.channel, t.file_instrument);
    let bit = trackColorName(t.track) + '  T' + t.track + '  ' + used;
    if (used !== t.file_instrument) bit += ' (file: ' + t.file_instrument + ')';
    bit += '  ch ' + t.channel + '  ' + t.note_count + ' notes';
    for (const p of t.pedals || []) bit += '  [' + p + ']';
    const div = document.createElement('div');
    div.textContent = bit;
    const rgb = NETLOGO_RGB[trackColor(t.track)];
    div.style.color = 'rgb(' + rgb.join(',') + ')';
    list.appendChild(div);
  }
}

function showTrackOverride() {
  const t = Number($('track').value);
  const name = t >= 0 && t < state.trackOverrides.length ? state.trackOverrides[t] : FROM_FILE;
  fillSelect($('trackInstrument'), [FROM_FILE, ...GM_INSTRUMENTS], name);
}

function applyLoadedSong(song, markOpened = false) {
  state.song = song;
  state.songName = song.name;
  state.songEnd = song.song_end || 0;
  state.songTime = 0;
  state.atEnd = false;
  state.doneIndex = 0;
  state.trackOverrides = new Array(64).fill(FROM_FILE);
  songLoadedForRecording();

  const cleanName = song.name.replace(/\.(mid|midi|kar|smf)$/i, '');
  $('songname').textContent = cleanName;
  document.title = 'Pianoroll — ' + cleanName;
  $('seek').max = String(Math.max(0.01, state.songEnd));
  $('seek').value = '0';
  $('tEnd').textContent = clock(state.songEnd);
  $('tNow').textContent = '0:00';
  $('songTime').textContent = '0.00';
  $('noteCount').textContent = String(song.notes ? song.notes.length : 0);
  refreshTracks();

  if (markOpened) {
    const sel = $('songfile');
    let opt = [...sel.options].find((o) => o.dataset.opened);
    if (!opt) {
      opt = document.createElement('option');
      opt.dataset.opened = '1';
      sel.insertBefore(opt, sel.firstChild);
    }
    opt.value = '__opened__';
    opt.textContent = 'Opened: ' + song.name;
    sel.value = '__opened__';
    status('Loaded ' + song.name, true);
  }
}

async function loadLibrary() {
  try {
    const m = await invoke('list_library');
    groups = (m.groups || []).map((g) => ({ value: g.slug, label: g.label }));
  } catch (e) {
    groups = [];
    status('The song library is missing: ' + e);
  }
  fillSelect($('folder'), groups);
}

async function chooseFolder(loadFirst = true) {
  const slug = $('folder').value;
  let files = [];
  try {
    const m = await invoke('list_folder', { slug });
    files = m.files || [];
  } catch (e) {
    status('No file list for ' + slug);
  }
  fillSelect($('songfile'), files.length ? files : ['(none)']);
  if (loadFirst && files.length) await loadSelected();
}

async function loadSelected() {
  const slug = $('folder').value;
  const name = $('songfile').value;
  if (!name || name === '(none)') return;
  try {
    const song = await invoke('load_library_song', { slug, name });
    applyLoadedSong(song, false);
  } catch (e) {
    status(String(e));
  }
}

async function openDialog() {
  try {
    const song = await invoke('open_midi_dialog');
    if (song) applyLoadedSong(song, true);
  } catch (e) {
    status(String(e));
  }
}

async function openPath(filePath) {
  try {
    const song = await invoke('load_midi_path', { path: filePath });
    if (song) applyLoadedSong(song, true);
  } catch (e) {
    status(String(e));
  }
}

function updatePlayButton() {
  const b = $('play');
  b.classList.toggle('on', state.running);
  b.innerHTML = state.running ? '&#10074;&#10074; Pause' : '&#9654; Play';
}

async function togglePlayback() {
  if (!state.song) return;
  const wasRun = state.running;
  const wasEnd = state.atEnd;
  if (wasRun) {
    state.running = false;
    await invoke('playback_pause');
    updatePlayButton();
    if (rec.phase === 'recording') {
      rec.playbackPaused();
      await invoke('record_pause');
      renderRecorder();
    }
  } else {
    const resumed = !wasEnd && rec.phase === 'paused';
    if (resumed) {
      rec.playbackResumed();
      await invoke('record_resume');
      renderRecorder();
    } else {
      const action = rec.playbackStarted();
      if (action === 'start') {
        try {
          await invoke('record_start', { mode: rec.recordedMode, songName: state.songName });
        } catch (e) {
          status('Could not start recording: ' + e);
        }
      } else if (action === 'clear') {
        await invoke('record_clear');
      }
      renderRecorder();
    }
    state.running = true;
    await invoke('playback_play');
    updatePlayButton();
  }
}

async function stopPlayback() {
  state.running = false;
  state.songTime = 0;
  state.doneIndex = 0;
  await invoke('playback_stop');
  updatePlayButton();
  if (rec.phase === 'recording' || rec.phase === 'paused') {
    await finishRecording();
  }
}

async function seekTo(t) {
  if (!state.song) return;
  const clamped = Math.max(0, Math.min(state.songEnd, t));
  state.songTime = clamped;
  state.doneIndex = 0;
  await invoke('playback_seek', { time: clamped });
}

// ----- Recording UI & lifecycle -----
const rec = R.createRecordState('video');
let recBusyFinishing = false;

function renderRecorder() {
  const btn = $('record');
  const recording = rec.phase === 'recording' || rec.phase === 'paused';
  btn.classList.toggle('armed', rec.armed && !recording);
  btn.classList.toggle('recording', recording);
  btn.setAttribute('aria-pressed', String(rec.armed));
  btn.disabled = rec.busy;
  $('recordLabel').textContent = recording ? 'Recording' : rec.armed ? 'Record: On' : 'Record';
  for (const [id, m] of [['modeAudio', 'audio'], ['modeVideo', 'video']]) {
    const b = $(id);
    b.classList.toggle('on', rec.mode === m);
    b.setAttribute('aria-checked', String(rec.mode === m));
    b.disabled = rec.busy;
  }
  const st = $('recStatus');
  st.classList.toggle('paused', rec.phase === 'paused');
  st.classList.toggle('finalizing', rec.phase === 'finalizing');
  if (rec.phase === 'recording') {
    st.hidden = false;
    $('recText').textContent = 'REC ' + R.formatClock(state.recordedSec);
  } else if (rec.phase === 'paused') {
    st.hidden = false;
    $('recText').textContent = 'REC paused ' + R.formatClock(state.recordedSec);
  } else if (rec.phase === 'finalizing') {
    st.hidden = false;
    $('recText').textContent = 'Finalizing ' + R.extensionFor(rec.recordedMode).toUpperCase() + '…';
  } else {
    st.hidden = true;
  }
  const dl = $('download');
  dl.hidden = !rec.ready;
  if (rec.ready) dl.textContent = 'Download ' + R.extensionFor(rec.recordedMode).toUpperCase();
}

async function finishRecording() {
  if (recBusyFinishing) return;
  recBusyFinishing = true;
  const stats = await invoke('get_audio_stats');
  state.recordedSec = stats.recorded_sec || 0;
  const action = rec.playbackEnded(state.recordedSec);
  if (action === 'discard') {
    await invoke('record_discard');
    status('Recording was too short, so nothing was saved.', true);
  } else if (action === 'finalize') {
    renderRecorder();
    const res = await invoke('record_finish');
    rec.finalized(!!(res && res.ok));
    if (res && res.ok) {
      status(res.name + ' is ready. Click Download ' + R.extensionFor(res.mode).toUpperCase() + '.', true);
    } else {
      status('Could not make the recording: ' + ((res && res.error) || 'unknown error'));
    }
    window.__pianorollLastRecording = res;
  }
  recBusyFinishing = false;
  renderRecorder();
}

function songLoadedForRecording() {
  if (rec.phase === 'recording' || rec.phase === 'paused') {
    rec.playbackEnded(0);
    invoke('record_clear').catch(() => {});
  } else if (rec.songChanged() === 'clear') {
    invoke('record_clear').catch(() => {});
  }
  renderRecorder();
}

async function downloadRecording() {
  try {
    const res = await invoke('record_save');
    if (res && res.ok) status('Saved ' + res.path, true);
    else if (res && res.error) status(res.error);
  } catch (e) {
    status('Could not save the recording: ' + e);
  }
}

// ----- Drawing: 88-key piano roll + animated pedals -----
const canvas = $('view');
const ctx = canvas.getContext('2d');
const pedalBar = $('pedalBar');
const COLS = KEY_COUNT;
const ROWS = WORLD.maxPycor - WORLD.minPycor + 1;
let ps = 5;
let psx = 5;
let dpr = 1;

function pedalBarHeight(canvasH) { return Math.round(Math.max(44, Math.min(76, canvasH * 0.12))); }

function resize() {
  const wrap = $('viewWrap');
  dpr = window.devicePixelRatio || 1;
  const cw = Math.floor(wrap.clientWidth);
  let ch = wrap.clientHeight;
  for (let i = 0; i < 3; i++) ch = Math.floor(wrap.clientHeight - pedalBarHeight(ch));
  psx = cw / COLS;
  ps = ch / ROWS;
  canvas.style.width = cw + 'px';
  canvas.style.height = ch + 'px';
  canvas.width = Math.floor(cw * dpr);
  canvas.height = Math.floor(ch * dpr);
  const bh = pedalBarHeight(ch);
  pedalBar.style.width = cw + 'px';
  pedalBar.style.height = bh + 'px';
  pedalBar.style.setProperty('--bh', bh + 'px');
}

const px = (x) => (x - WORLD.minPxcor) * psx;
const py = (y) => (WORLD.maxPycor + 0.5 - y) * ps;
const rgb = (c, a = 1) => 'rgba(' + c[0] + ',' + c[1] + ',' + c[2] + ',' + a + ')';

const pedalEls = {};
for (const el of pedalBar.querySelectorAll('.pedal')) pedalEls[el.dataset.pedal] = el;
const pedalShown = { soft: null, sostenuto: null, sustain: null };

function updatePedalBar(pedals) {
  for (const kind of Object.keys(pedalShown)) {
    const down = !!(pedals && pedals[kind]);
    if (pedalShown[kind] === down) continue;
    pedalShown[kind] = down;
    pedalEls[kind].classList.toggle('down', down);
    pedalEls[kind].setAttribute('aria-pressed', String(down));
  }
}

function computeView() {
  const t = state.songTime;
  const horizonSec = state.lookAhead > 0 ? state.lookAhead : 5.0;
  const horizon = t + horizonSec;
  const top = WORLD.maxPycor + 0.49;
  const timeY = (sec) => 4.5 + ((sec - t) / horizonSec) * (WORLD.maxPycor - 4.5);

  const bars = [];
  const lit = new Map();
  const notes = state.song ? state.song.notes : [];

  if (state.doneIndex > notes.length) state.doneIndex = 0;
  while (state.doneIndex > 0 && notes[state.doneIndex - 1].start + notes[state.doneIndex - 1].duration >= t - 0.05) {
    state.doneIndex--;
  }
  while (state.doneIndex < notes.length && notes[state.doneIndex].start + notes[state.doneIndex].duration < t - 0.05) {
    state.doneIndex++;
  }

  for (let i = state.doneIndex; i < notes.length && notes[i].start <= horizon; i++) {
    const n = notes[i];
    const ends = n.start + n.duration;
    if (ends < t - 0.05) continue;
    if (n.pitch < LOW_KEY || n.pitch > HIGH_KEY) continue;
    let y0 = timeY(n.start);
    let y1 = timeY(ends);
    if (y0 < 4.5) y0 = 4.5;
    if (y0 > top) y0 = top;
    if (y1 > top) y1 = top;
    if (y1 < y0 + 0.15) y1 = y0 + 0.15;
    if (y1 > top) y1 = top;
    const color = trackColor(n.track);
    bars.push({ x: n.pitch - LOW_KEY, y0, y1, color });
    if (n.start <= t && t < ends) lit.set(n.pitch - LOW_KEY, color);
  }

  const pedals = { soft: false, sostenuto: false, sustain: false };
  const plist = state.song ? state.song.pedals : [];
  for (let i = 0; i < plist.length; i++) {
    const p = plist[i];
    if (p.start <= t && t < p.end) pedals[p.kind] = true;
  }

  return { songTime: t, bars, lit, pedals };
}

function draw() {
  const v = computeView();
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.fillStyle = '#000';
  ctx.fillRect(0, 0, COLS * psx, ROWS * ps);

  const keyTop = py(4.5);
  const keyH = 5 * ps;
  const userKeys = new Set(pressed.values());
  for (let x = 0; x < KEY_COUNT; x++) {
    const pitch = x + LOW_KEY;
    const lit = v.lit.get(x);
    const mine = userKeys.has(pitch);
    if (lit != null || mine) {
      ctx.fillStyle = lit != null ? rgb(NETLOGO_RGB[lit]) : '#bdbdbd';
      ctx.fillRect(px(x), keyTop, psx, keyH);
    } else {
      ctx.fillStyle = '#fff';
      ctx.fillRect(px(x), keyTop, psx, keyH);
      if (blackKey(pitch)) {
        ctx.fillStyle = '#000';
        ctx.fillRect(px(x), keyTop, psx, 3 * ps);
      }
    }
    if (psx >= 4 && (pitch % 12 === 0 || pitch % 12 === 5)) {
      ctx.fillStyle = 'rgba(0,0,0,0.28)';
      ctx.fillRect(px(x), keyTop + 3 * ps, Math.max(1, psx * 0.08), 2 * ps);
    }
  }

  ctx.fillStyle = 'rgba(255,255,255,0.05)';
  for (let x = 0; x < KEY_COUNT; x++) {
    if ((x + LOW_KEY) % 12 === 0) ctx.fillRect(px(x), 0, 1, keyTop);
  }

  const w = Math.max(2, psx * 0.62);
  ctx.lineCap = 'round';
  for (const b of v.bars) {
    const c = NETLOGO_RGB[b.color];
    const cx = px(b.x) + psx / 2;
    const yTop = py(b.y1);
    const yBot = py(b.y0);
    ctx.fillStyle = rgb(c);
    ctx.fillRect(cx - w / 2, yTop, w, Math.max(1, yBot - yTop));
  }

  updatePedalBar(v.pedals);
  $('songTime').textContent = v.songTime.toFixed(2);
  $('tNow').textContent = clock(v.songTime);
  const seek = $('seek');
  if (document.activeElement !== seek) seek.value = String(v.songTime);
}

function pitchAt(e) {
  const r = canvas.getBoundingClientRect();
  const x = Math.floor((e.clientX - r.left) / (r.width / COLS)) + WORLD.minPxcor;
  const y = WORLD.maxPycor + 0.5 - (e.clientY - r.top) / (r.height / ROWS);
  if (y > 4.5 || x < 0 || x >= KEY_COUNT) return null;
  return x + LOW_KEY;
}

function wireKeys() {
  canvas.addEventListener('pointerdown', (e) => {
    const pitch = pitchAt(e);
    if (pitch == null) return;
    canvas.setPointerCapture(e.pointerId);
    pressed.set(e.pointerId, pitch);
    invoke('key_note_on', { program: keyInstrument(), pitch, velocity: 100 }).catch(() => {});
  });
  const release = (e) => {
    const pitch = pressed.get(e.pointerId);
    if (pitch == null) return;
    pressed.delete(e.pointerId);
    invoke('key_note_off', { pitch }).catch(() => {});
  };
  canvas.addEventListener('pointerup', release);
  canvas.addEventListener('pointercancel', release);
}

function wireUI() {
  $('play').addEventListener('click', togglePlayback);
  $('stop').addEventListener('click', stopPlayback);
  $('open').addEventListener('click', openDialog);
  $('folder').addEventListener('change', () => chooseFolder(true));
  $('songfile').addEventListener('change', () => { if ($('songfile').value !== '__opened__') loadSelected(); });

  $('tempo').addEventListener('input', (e) => {
    const v = Number(e.target.value);
    $('tempoOut').textContent = v.toFixed(2);
    invoke('set_tempo_scale', { scale: v }).catch(() => {});
  });
  $('volume').addEventListener('input', (e) => {
    const v = Number(e.target.value);
    $('volumeOut').textContent = String(v);
    invoke('set_volume', { volume: v }).catch(() => {});
  });
  $('look').addEventListener('input', (e) => {
    const v = Number(e.target.value);
    $('lookOut').textContent = v.toFixed(1);
    state.lookAhead = v;
  });
  const syncReverb = () => {
    state.reverb = $('reverb').checked;
    state.reverbLevel = Number($('reverbLevel').value);
    $('reverbOut').textContent = String(state.reverbLevel);
    invoke('set_reverb', { enabled: state.reverb, level: state.reverbLevel }).catch(() => {});
  };
  $('reverb').addEventListener('change', syncReverb);
  $('reverbLevel').addEventListener('input', syncReverb);

  const syncVibrato = () => {
    state.vibrato = $('vibrato').checked;
    state.vibratoDepth = Number($('vibratoDepth').value);
    $('vibratoOut').textContent = String(state.vibratoDepth);
    invoke('set_vibrato', { enabled: state.vibrato, depth: state.vibratoDepth }).catch(() => {});
  };
  $('vibrato').addEventListener('change', syncVibrato);
  $('vibratoDepth').addEventListener('input', syncVibrato);

  fillSelect($('instrument'), [FROM_FILE, ...GM_INSTRUMENTS], FROM_FILE);
  $('instrument').addEventListener('change', (e) => {
    state.instrument = e.target.value;
    invoke('set_instrument', { program: programIndex(state.instrument) }).catch(() => {});
    refreshTracks();
  });

  $('track').addEventListener('change', showTrackOverride);
  $('trackInstrument').addEventListener('change', (e) => {
    const t = Number($('track').value);
    if (t >= 0 && t < state.trackOverrides.length) {
      state.trackOverrides[t] = e.target.value;
      invoke('set_track_instrument', { track: t, program: programIndex(e.target.value) }).catch(() => {});
      refreshTracks();
    }
  });

  $('seek').addEventListener('input', (e) => seekTo(Number(e.target.value)));

  window.addEventListener('keydown', (e) => {
    if (e.target && (e.target.tagName === 'SELECT' || e.target.tagName === 'INPUT') && e.target.type !== 'range' && e.target.type !== 'checkbox') return;
    if (e.code === 'Space') { e.preventDefault(); togglePlayback(); }
  });

  $('record').addEventListener('click', () => { rec.clickRecord(); renderRecorder(); });
  $('modeAudio').addEventListener('click', () => { rec.setMode('audio'); renderRecorder(); });
  $('modeVideo').addEventListener('click', () => { rec.setMode('video'); renderRecorder(); });
  $('download').addEventListener('click', downloadRecording);
  renderRecorder();

  // Menu actions from Rust
  listen('menu-action', (event) => {
    const action = event.payload;
    if (action === 'open') openDialog();
    else if (action === 'toggle') togglePlayback();
    else if (action === 'stop') stopPlayback();
    else if (action === 'back') seekTo(state.songTime - 5);
    else if (action === 'forward') seekTo(state.songTime + 5);
    else if (action === 'about') {
      status('Pianoroll (Rust + Tauri v2). Songs: public domain piano rolls and scores. SoundFont: GeneralUser GS v2.0.3 (S. Christian Collins). Recording: FFmpeg (GPL-3.0).', true);
    }
  });

  // Native Tauri drag-and-drop
  const wrap = $('viewWrap');
  getCurrentWebview().onDragDropEvent((ev) => {
    const p = ev.payload;
    if (p.type === 'over' || p.type === 'enter') {
      wrap.classList.add('dragging');
    } else if (p.type === 'leave') {
      wrap.classList.remove('dragging');
    } else if (p.type === 'drop') {
      wrap.classList.remove('dragging');
      if (p.paths && p.paths.length) openPath(p.paths[0]);
    }
  }).catch(() => {});

  // HTML5 drag-drop fallback
  wrap.addEventListener('dragover', (e) => { e.preventDefault(); wrap.classList.add('dragging'); });
  wrap.addEventListener('dragleave', () => wrap.classList.remove('dragging'));
  wrap.addEventListener('drop', async (e) => {
    e.preventDefault();
    wrap.classList.remove('dragging');
    const f = e.dataTransfer && e.dataTransfer.files && e.dataTransfer.files[0];
    if (f) {
      const bytes = Array.from(new Uint8Array(await f.arrayBuffer()));
      const song = await invoke('load_midi_bytes', { bytes, name: f.name });
      applyLoadedSong(song, true);
    }
  });
}

function pollAudio() {
  if (pollInFlight) return;
  pollInFlight = true;
  invoke('get_audio_stats')
    .then((s) => {
      state.songTime = s.song_time;
      state.running = s.running;
      state.atEnd = s.at_end;
      state.recordedSec = s.recorded_sec;
      if (wasRunning !== state.running) {
        wasRunning = state.running;
        updatePlayButton();
        if (!state.running && state.atEnd && (rec.phase === 'recording' || rec.phase === 'paused')) {
          finishRecording();
        }
      }
      if (rec.phase === 'recording') {
        $('recText').textContent = 'REC ' + R.formatClock(state.recordedSec);
      }
    })
    .catch(() => {})
    .finally(() => { pollInFlight = false; });
}

function frame() {
  pollAudio();
  draw();
  requestAnimationFrame(frame);
}

async function runVerification(cfg) {
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const outDir = cfg.outDir || '/tmp/pianoroll-verify';
  const mode = cfg.verify;
  const report = { mode, ok: false, errors: [] };
  try {
    if (mode === 'rvalkyri60') {
      // Load classical/rvalkyri.mid, play for 62 seconds, take screenshots, measure audio telemetry
      $('folder').value = 'classical';
      await chooseFolder(false);
      $('songfile').value = 'rvalkyri.mid';
      await loadSelected();
      await sleep(300);
      await invoke('take_screenshot', { outPath: outDir + '/01-loaded.jpg' });
      const before = await invoke('get_audio_stats');
      await togglePlayback();
      await sleep(10000);
      await invoke('take_screenshot', { outPath: outDir + '/02-playing-rvalkyri.jpg' });
      await sleep(52000);
      const after = await invoke('get_audio_stats');
      await togglePlayback();
      report.song = state.songName;
      report.notes = state.song ? state.song.notes.length : 0;
      report.before = before;
      report.after = after;
      report.deltaCallbacks = after.callback_count - before.callback_count;
      report.deltaOverruns = after.overrun_count - before.overrun_count;
      report.deltaStreamErrors = after.stream_error_count - before.stream_error_count;
      report.songTimeReached = after.song_time;
      report.ok = after.song_time >= 60.0 && report.deltaOverruns === 0 && report.deltaStreamErrors === 0;
    } else if (mode === 'record_mp4') {
      if (cfg.cliMidi) {
        await openPath(cfg.cliMidi);
        $('modeVideo').click();
        if (!rec.armed) $('record').click();
        await sleep(200);
        await togglePlayback();
        await sleep(1500);
        await invoke('take_screenshot', { outPath: outDir + '/03-recording-mp4.jpg' });
        const t0 = performance.now();
        while ((state.running || rec.phase === 'recording' || rec.phase === 'finalizing' || recBusyFinishing) && performance.now() - t0 < 30000) {
          await sleep(200);
        }
        report.mp4 = window.__pianorollLastRecording || null;
        if (report.mp4 && report.mp4.ok) {
          report.saved = await invoke('record_save');
        }
        report.ok = !!(report.mp4 && report.mp4.ok);
      }
    } else if (mode === 'record') {
      // 1. Record MP3 of a short piece (5s clip)
      $('folder').value = 'classical';
      await chooseFolder(false);
      $('songfile').value = 'rvalkyri.mid';
      await loadSelected();
      $('modeAudio').click();
      $('record').click();
      await togglePlayback();
      await sleep(6000);
      await stopPlayback();
      while (recBusyFinishing || rec.phase === 'finalizing') await sleep(100);
      report.mp3 = window.__pianorollLastRecording || null;
      if (report.mp3 && report.mp3.ok) {
        await invoke('record_save'); // uses PIANOROLL_SAVE_TO if set, or we copy separately
      }
      // 2. Record MP4 of a silent-lead-in MIDI file passed via cliMidi
      if (cfg.cliMidi) {
        await openPath(cfg.cliMidi);
        $('modeVideo').click();
        $('record').click();
        await sleep(200);
        await togglePlayback();
        await sleep(1500);
        await invoke('take_screenshot', { outPath: outDir + '/03-recording-mp4.jpg' });
        // Wait for natural end of the short lead-in test MIDI
        const t0 = performance.now();
        while ((state.running || rec.phase === 'recording' || rec.phase === 'finalizing' || recBusyFinishing) && performance.now() - t0 < 30000) {
          await sleep(200);
        }
        report.mp4 = window.__pianorollLastRecording || null;
      }
      report.ok = !!(report.mp3 && report.mp3.ok && (!cfg.cliMidi || (report.mp4 && report.mp4.ok)));
    }
  } catch (e) {
    report.errors.push(String(e));
  }
  await invoke('write_verify_report', { path: outDir + '/report-' + mode + '.json', contents: JSON.stringify(report, null, 2) });
  await sleep(200);
  await invoke('exit_app');
}

async function main() {
  wireUI();
  wireKeys();
  resize();
  new ResizeObserver(resize).observe($('viewWrap'));
  await loadLibrary();
  const cfg = await invoke('get_launch_config').catch(() => ({}));
  if (cfg.cliMidi && !cfg.verify) {
    await openPath(cfg.cliMidi);
  } else if (groups.length) {
    await chooseFolder(true);
  }
  requestAnimationFrame(frame);
  if (cfg.verify) {
    setTimeout(() => runVerification(cfg), 400);
  }
}

main();
