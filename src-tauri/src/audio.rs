//! Native Rust SoundFont2 audio engine using cpal + rustysynth.
//!
//! Real-time safety guarantees in the cpal audio callback:
//! - Zero mutexes or locks (only lock-free atomics and bounded crossbeam try_recv/try_send).
//! - Zero heap allocations or deallocations (pre-allocated scratch buffers, inline
//!   fixed-size active voice table, recycled PCM recording buffer pool, and replaced
//!   songs sent back to a background reaper thread to drop).
//! - Sub-chunked 64-frame scheduling (~1.3 ms at 48 kHz) with NoteOff strictly before
//!   NoteOn so repeated notes (e.g. Joplin's Maple Leaf Rag) are never swallowed.

use crate::midi::{ControlKind, ParsedSong};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::{bounded, Receiver, Sender};
use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};
use serde::Serialize;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

const SCRATCH_FRAMES: usize = 4096;
const SCHED_CHUNK: usize = 64;
const MAX_ACTIVE_VOICES: usize = 256;
const MAX_TRACK_OVERRIDES: usize = 64;
pub const PCM_POOL_COUNT: usize = 64;
pub const PCM_CHUNK_FLOATS: usize = SCRATCH_FRAMES * 2;

#[derive(Debug, Clone, Serialize)]
pub struct AudioStats {
    pub sample_rate: u32,
    pub song_time: f64,
    pub running: bool,
    pub at_end: bool,
    pub recorded_frames: u64,
    pub recorded_sec: f64,
    pub callback_count: u64,
    pub frames_rendered: u64,
    pub overrun_count: u64,
    pub max_callback_us: u64,
    pub stream_error_count: u64,
    pub pcm_dropped_chunks: u64,
}

pub struct AudioTelemetry {
    pub sample_rate: AtomicU32,
    pub song_time_bits: AtomicU64,
    pub running: AtomicBool,
    pub at_end: AtomicBool,
    pub recorded_frames: AtomicU64,
    pub callback_count: AtomicU64,
    pub frames_rendered: AtomicU64,
    pub overrun_count: AtomicU64,
    pub max_callback_us: AtomicU64,
    pub stream_error_count: AtomicU64,
    pub pcm_dropped_chunks: AtomicU64,
}

impl AudioTelemetry {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: AtomicU32::new(sample_rate),
            song_time_bits: AtomicU64::new(0.0f64.to_bits()),
            running: AtomicBool::new(false),
            at_end: AtomicBool::new(false),
            recorded_frames: AtomicU64::new(0),
            callback_count: AtomicU64::new(0),
            frames_rendered: AtomicU64::new(0),
            overrun_count: AtomicU64::new(0),
            max_callback_us: AtomicU64::new(0),
            stream_error_count: AtomicU64::new(0),
            pcm_dropped_chunks: AtomicU64::new(0),
        }
    }

    pub fn snapshot(&self) -> AudioStats {
        let sr = self.sample_rate.load(Ordering::Relaxed).max(1);
        let rec_frames = self.recorded_frames.load(Ordering::Relaxed);
        AudioStats {
            sample_rate: sr,
            song_time: f64::from_bits(self.song_time_bits.load(Ordering::Relaxed)),
            running: self.running.load(Ordering::Relaxed),
            at_end: self.at_end.load(Ordering::Relaxed),
            recorded_frames: rec_frames,
            recorded_sec: rec_frames as f64 / sr as f64,
            callback_count: self.callback_count.load(Ordering::Relaxed),
            frames_rendered: self.frames_rendered.load(Ordering::Relaxed),
            overrun_count: self.overrun_count.load(Ordering::Relaxed),
            max_callback_us: self.max_callback_us.load(Ordering::Relaxed),
            stream_error_count: self.stream_error_count.load(Ordering::Relaxed),
            pcm_dropped_chunks: self.pcm_dropped_chunks.load(Ordering::Relaxed),
        }
    }

    pub fn recorded_sec(&self) -> f64 {
        let sr = self.sample_rate.load(Ordering::Relaxed).max(1);
        self.recorded_frames.load(Ordering::Relaxed) as f64 / sr as f64
    }
}

pub enum AudioCommand {
    LoadSong(Box<ParsedSong>),
    Play,
    Pause,
    Stop,
    Seek(f64),
    SetTempoScale(f64),
    SetVolume(u8),
    SetReverb(bool, u8),
    SetVibrato(bool, u8),
    SetInstrument(Option<u8>),
    SetTrackInstrument(usize, Option<u8>),
    KeyNoteOn { program: u8, pitch: u8, velocity: u8 },
    KeyNoteOff { pitch: u8 },
    RecordingStart,
    RecordingPause,
    RecordingResume,
    RecordingStop,
}

#[derive(Clone, Copy)]
struct ActiveVoice {
    active: bool,
    end_time: f64,
    synth_ch: i32,
    pitch: i32,
}

impl ActiveVoice {
    const EMPTY: Self = Self {
        active: false,
        end_time: 0.0,
        synth_ch: 0,
        pitch: 0,
    };
}

/// Pure lock-free, allocation-free audio kernel owned exclusively by the audio callback.
pub struct AudioKernel {
    synth: Synthesizer,
    sample_rate: f64,
    left: Vec<f32>,
    right: Vec<f32>,
    song: Option<Box<ParsedSong>>,
    running: bool,
    at_end: bool,
    song_time: f64,
    next_note: usize,
    next_ctrl: usize,
    voices: [ActiveVoice; MAX_ACTIVE_VOICES],
    tempo_scale: f64,
    volume: u8,
    reverb: bool,
    reverb_level: u8,
    vibrato: bool,
    vibrato_depth: u8,
    global_instrument: Option<u8>,
    track_overrides: [Option<u8>; MAX_TRACK_OVERRIDES],
    ch_programs: [u8; 16],
    key_program: u8,
    recording_active: bool,
    cmd_rx: Receiver<AudioCommand>,
    reaper_tx: Sender<Box<ParsedSong>>,
    pcm_free_rx: Receiver<Vec<f32>>,
    pcm_full_tx: Sender<Vec<f32>>,
    telemetry: Arc<AudioTelemetry>,
}

/// Returns true for sustained melodic GM instruments (bowed strings, winds,
/// brass, voice, sustained pads) where connected notes should crossfade
/// smoothly instead of dipping across note boundaries. Excludes piano,
/// plucked strings, chromatic percussion, and drums.
pub fn is_sustained_instrument(program: u8) -> bool {
    matches!(
        program,
        40..=44 | 48..=54 | 56..=79 | 88..=95 | 109..=111
    )
}

/// Maximum gap (seconds) between consecutive different-pitch notes on a
/// sustained instrument that is treated as a connected legato transition.
/// Real rests and staccato gaps (> 60 ms) are left untouched.
const LEGATO_MAX_GAP_SEC: f64 = 0.060;
/// Overlap (seconds) that the previous sustained note rings into the next
/// note attack ramp so the combined level stays continuous.
const LEGATO_OVERLAP_SEC: f64 = 0.085;
const MELODIC_CHANNELS: [i32; 15] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 12, 13, 14, 15];
const KEY_SYNTH_CHANNEL: i32 = 15;

impl AudioKernel {
    pub fn new(
        soundfont: Arc<SoundFont>,
        sample_rate: u32,
        cmd_rx: Receiver<AudioCommand>,
        reaper_tx: Sender<Box<ParsedSong>>,
        pcm_free_rx: Receiver<Vec<f32>>,
        pcm_full_tx: Sender<Vec<f32>>,
        telemetry: Arc<AudioTelemetry>,
    ) -> Result<Self, String> {
        let mut settings = SynthesizerSettings::new(sample_rate as i32);
        settings.enable_reverb_and_chorus = true;
        settings.maximum_polyphony = 128;
        let synth = Synthesizer::new(&soundfont, &settings).map_err(|e| format!("synth init: {e:?}"))?;
        let mut k = Self {
            synth,
            sample_rate: sample_rate as f64,
            left: vec![0.0f32; SCRATCH_FRAMES],
            right: vec![0.0f32; SCRATCH_FRAMES],
            song: None,
            running: false,
            at_end: false,
            song_time: 0.0,
            next_note: 0,
            next_ctrl: 0,
            voices: [ActiveVoice::EMPTY; MAX_ACTIVE_VOICES],
            tempo_scale: 1.0,
            volume: 100,
            reverb: true,
            reverb_level: 30,
            vibrato: true,
            vibrato_depth: 50,
            global_instrument: None,
            track_overrides: [None; MAX_TRACK_OVERRIDES],
            ch_programs: [0; 16],
            key_program: 0,
            recording_active: false,
            cmd_rx,
            reaper_tx,
            pcm_free_rx,
            pcm_full_tx,
            telemetry,
        };
        k.apply_reverb();
        Ok(k)
    }

    fn clear_voices(&mut self) {
        self.synth.note_off_all(false);
        for v in &mut self.voices {
            v.active = false;
        }
    }

    fn reset_controllers(&mut self) {
        for ch in 0..16i32 {
            self.synth.process_midi_message(ch, 0xB0, 64, 0);
            self.synth.process_midi_message(ch, 0xB0, 66, 0);
            self.synth.process_midi_message(ch, 0xB0, 67, 0);
            self.synth.process_midi_message(ch, 0xB0, 1, 0);
            self.synth.process_midi_message(ch, 0xE0, 0, 64);
        }
        self.apply_reverb();
    }

    fn apply_reverb(&mut self) {
        let cc91 = if self.reverb {
            ((self.reverb_level as i32) * 127 / 100).clamp(0, 127)
        } else {
            0
        };
        for ch in 0..16i32 {
            self.synth.process_midi_message(ch, 0xB0, 91, cc91);
        }
    }

    fn apply_vibrato_cc(&mut self, ch: i32, raw_mod: u8) {
        let val = if self.vibrato {
            let scaled = (raw_mod as f32) * (self.vibrato_depth as f32 / 50.0);
            scaled.round().clamp(0.0, 127.0) as i32
        } else {
            0
        };
        self.synth.process_midi_message(ch, 0xB0, 1, val);
    }

    fn seek_cursors(&mut self, t: f64) {
        if let Some(song) = &self.song {
            let clamped = t.clamp(0.0, song.song_end.max(0.0));
            self.song_time = clamped;
            self.at_end = false;
            self.next_note = song.notes.partition_point(|n| n.start < clamped);
            self.next_ctrl = song.controls.partition_point(|c| c.time < clamped);
        } else {
            self.song_time = 0.0;
            self.next_note = 0;
            self.next_ctrl = 0;
        }
    }

    fn drain_commands(&mut self) {
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            match cmd {
                AudioCommand::LoadSong(new_song) => {
                    self.clear_voices();
                    self.reset_controllers();
                    if let Some(old) = self.song.replace(new_song) {
                        let _ = self.reaper_tx.try_send(old);
                    }
                    self.song_time = 0.0;
                    self.next_note = 0;
                    self.next_ctrl = 0;
                    self.at_end = false;
                    self.track_overrides = [None; MAX_TRACK_OVERRIDES];
                }
                AudioCommand::Play => {
                    if self.song.is_some() {
                        if self.at_end {
                            self.clear_voices();
                            self.reset_controllers();
                            self.seek_cursors(0.0);
                        }
                        self.running = true;
                    }
                }
                AudioCommand::Pause => {
                    self.running = false;
                    self.clear_voices();
                }
                AudioCommand::Stop => {
                    self.running = false;
                    self.clear_voices();
                    self.reset_controllers();
                    self.seek_cursors(0.0);
                }
                AudioCommand::Seek(t) => {
                    self.clear_voices();
                    self.reset_controllers();
                    self.seek_cursors(t);
                }
                AudioCommand::SetTempoScale(scale) => {
                    if scale.is_finite() && scale > 0.05 {
                        self.tempo_scale = scale.clamp(0.1, 4.0);
                    }
                }
                AudioCommand::SetVolume(v) => {
                    self.volume = v.min(127);
                }
                AudioCommand::SetReverb(on, level) => {
                    self.reverb = on;
                    self.reverb_level = level.min(100);
                    self.apply_reverb();
                }
                AudioCommand::SetVibrato(on, depth) => {
                    self.vibrato = on;
                    self.vibrato_depth = depth.min(100);
                    if !on {
                        for ch in 0..16i32 {
                            self.synth.process_midi_message(ch, 0xB0, 1, 0);
                        }
                    }
                }
                AudioCommand::SetInstrument(inst) => {
                    self.global_instrument = inst.map(|p| p.min(127));
                }
                AudioCommand::SetTrackInstrument(track, inst) => {
                    if track < MAX_TRACK_OVERRIDES {
                        self.track_overrides[track] = inst.map(|p| p.min(127));
                    }
                }
                AudioCommand::KeyNoteOn { program, pitch, velocity } => {
                    let prog = program.min(127);
                    if self.key_program != prog {
                        self.synth.process_midi_message(KEY_SYNTH_CHANNEL, 0xC0, prog as i32, 0);
                        self.key_program = prog;
                        self.ch_programs[KEY_SYNTH_CHANNEL as usize] = prog;
                    }
                    self.synth.note_on(KEY_SYNTH_CHANNEL, pitch.min(127) as i32, velocity.min(127) as i32);
                }
                AudioCommand::KeyNoteOff { pitch } => {
                    self.synth.note_off(KEY_SYNTH_CHANNEL, pitch.min(127) as i32);
                }
                AudioCommand::RecordingStart => {
                    self.telemetry.recorded_frames.store(0, Ordering::Relaxed);
                    self.recording_active = true;
                }
                AudioCommand::RecordingPause => {
                    self.recording_active = false;
                }
                AudioCommand::RecordingResume => {
                    self.recording_active = true;
                }
                AudioCommand::RecordingStop => {
                    self.recording_active = false;
                }
            }
        }
    }

    fn resolve_synth_channel_and_program(&self, track: usize, midi_ch: u8, file_program: u8) -> (i32, Option<u8>) {
        if track < MAX_TRACK_OVERRIDES {
            if let Some(p) = self.track_overrides[track] {
                let ch = MELODIC_CHANNELS[track % (MELODIC_CHANNELS.len() - 1)];
                return (ch, Some(p));
            }
        }
        if let Some(p) = self.global_instrument {
            let ch = MELODIC_CHANNELS[track % (MELODIC_CHANNELS.len() - 1)];
            return (ch, Some(p));
        }
        if midi_ch == 9 {
            return (9, None);
        }
        let ch = MELODIC_CHANNELS[(track + midi_ch as usize) % (MELODIC_CHANNELS.len() - 1)];
        (ch, Some(file_program))
    }

    fn step_scheduler(&mut self, chunk_frames: usize) {
        if !self.running {
            return;
        }
        let song_end = match &self.song {
            Some(s) => s.song_end,
            None => return,
        };

        let dt = (chunk_frames as f64 / self.sample_rate) * self.tempo_scale;
        self.song_time += dt;

        // 1. Fire due NoteOffs FIRST (strictly before NoteOns at the same timestamp).
        let now = self.song_time;
        for v in &mut self.voices {
            if v.active && v.end_time <= now {
                self.synth.note_off(v.synth_ch, v.pitch);
                v.active = false;
            }
        }

        // 2. Fire due ControlEvents.
        if let Some(song) = &self.song {
            let ctrl_len = song.controls.len();
            while self.next_ctrl < ctrl_len && song.controls[self.next_ctrl].time <= now {
                let c = &song.controls[self.next_ctrl];
                let ch = if c.channel == 9 {
                    9
                } else {
                    MELODIC_CHANNELS[(c.track + c.channel as usize) % (MELODIC_CHANNELS.len() - 1)]
                };
                match c.kind {
                    ControlKind::Mod => {
                        let raw = c.value.round().clamp(0.0, 127.0) as u8;
                        let val = if self.vibrato {
                            ((raw as f32) * (self.vibrato_depth as f32 / 50.0)).round().clamp(0.0, 127.0) as i32
                        } else {
                            0
                        };
                        self.synth.process_midi_message(ch, 0xB0, 1, val);
                    }
                    ControlKind::Bend => {
                        let norm = (c.value / 200.0).clamp(-1.0, 1.0);
                        let b14 = ((norm * 8192.0) + 8192.0).round().clamp(0.0, 16383.0) as i32;
                        self.synth.process_midi_message(ch, 0xE0, b14 & 0x7f, (b14 >> 7) & 0x7f);
                    }
                    ControlKind::Level => {
                        let cc7 = (c.value * 100.0).round().clamp(0.0, 127.0) as i32;
                        self.synth.process_midi_message(ch, 0xB0, 7, cc7);
                    }
                    ControlKind::Sustain | ControlKind::Sostenuto | ControlKind::Soft => {}
                }
                self.next_ctrl += 1;
            }
        }

        // 3. Fire due NoteOns.
        let notes_len = self.song.as_ref().map(|s| s.notes.len()).unwrap_or(0);
        while self.next_note < notes_len {
            let (start, duration, pitch, velocity, track, midi_ch, program, soft, _level, modulation) = {
                let n = &self.song.as_ref().unwrap().notes[self.next_note];
                if n.start > now {
                    break;
                }
                (n.start, n.duration, n.pitch, n.velocity, n.track, n.channel, n.program, n.soft, n.level, n.modulation)
            };
            self.next_note += 1;

            let mut end_time = start + duration;
            if end_time <= now {
                continue;
            }

            let (synth_ch, prog_opt) = self.resolve_synth_channel_and_program(track, midi_ch, program);

            // For sustained instruments (strings, winds, brass, voice), if the next
            // note on the same track/channel is a DIFFERENT pitch and starts within
            // LEGATO_MAX_GAP_SEC of this note end (touching, slightly overlapping,
            // or a tiny notation legato gap), hold this note release slightly into
            // the next note attack ramp so there is no audible dip at the boundary.
            // Real rests (> 60 ms), same-pitch repeated notes, piano, plucked, and
            // percussion instruments are never altered.
            if let Some(prog) = prog_opt {
                if is_sustained_instrument(prog) {
                    if let Some(song) = &self.song {
                        let scan_end = (self.next_note + 24).min(song.notes.len());
                        for j in self.next_note..scan_end {
                            let nxt = &song.notes[j];
                            if nxt.start > end_time + LEGATO_MAX_GAP_SEC {
                                break;
                            }
                            if nxt.track == track && nxt.channel == midi_ch {
                                if nxt.pitch != pitch {
                                    let gap = nxt.start - end_time;
                                    if gap <= LEGATO_MAX_GAP_SEC {
                                        let target_end = nxt.start + LEGATO_OVERLAP_SEC;
                                        if target_end > end_time {
                                            end_time = target_end;
                                        }
                                    }
                                }
                                break;
                            }
                        }
                    }
                }
            }
            if let Some(prog) = prog_opt {
                if self.ch_programs[synth_ch as usize] != prog {
                    self.synth.process_midi_message(synth_ch, 0xC0, prog as i32, 0);
                    self.ch_programs[synth_ch as usize] = prog;
                }
            }

            if modulation > 0 {
                self.apply_vibrato_cc(synth_ch, modulation);
            }

            let pitch_i = pitch.min(127) as i32;
            for v in &mut self.voices {
                if v.active && v.synth_ch == synth_ch && v.pitch == pitch_i {
                    self.synth.note_off(synth_ch, pitch_i);
                    v.active = false;
                }
            }

            // Channel volume (CC 7) and expression (CC 11) reach the synth as CC 7
            // (ControlKind::Level), exactly as in 1.2.1 where `level` is a gain.
            // Multiplying them into the velocity as well attenuated twice and, for
            // quiet passages, pushed the velocity so low that rustysynth discarded
            // the voice as inaudible (note_gain < 1e-3), silencing whole notes.
            let eff_vel = ((velocity as f32) * soft)
                .round()
                .clamp(1.0, 127.0) as i32;
            self.synth.note_on(synth_ch, pitch_i, eff_vel);

            if let Some(slot) = self.voices.iter_mut().find(|v| !v.active) {
                *slot = ActiveVoice {
                    active: true,
                    end_time,
                    synth_ch,
                    pitch: pitch_i,
                };
            }
        }

        // 4. End of song check
        if song_end > 0.0 && self.song_time >= song_end {
            self.song_time = song_end;
            self.clear_voices();
            self.running = false;
            self.at_end = true;
        }
    }

    /// Render interleaved audio frames into out_interleaved.
    /// Strictly lock-free and allocation-free.
    pub fn render_block(&mut self, out_interleaved: &mut [f32], channels: usize) {
        let t0 = Instant::now();
        let total_frames = out_interleaved.len() / channels.max(1);
        let mut frame_offset = 0usize;

        while frame_offset < total_frames {
            self.drain_commands();
            let remain = total_frames - frame_offset;
            let chunk = remain.min(SCHED_CHUNK).min(SCRATCH_FRAMES);

            self.step_scheduler(chunk);

            self.synth.render(&mut self.left[..chunk], &mut self.right[..chunk]);

            let master_gain = (self.volume as f32) / 127.0;
            for i in 0..chunk {
                let l = (self.left[i] * master_gain).clamp(-1.0, 1.0);
                let r = (self.right[i] * master_gain).clamp(-1.0, 1.0);
                let base = (frame_offset + i) * channels;
                if channels == 1 {
                    out_interleaved[base] = (l + r) * 0.5;
                } else {
                    out_interleaved[base] = l;
                    out_interleaved[base + 1] = r;
                    for extra in 2..channels {
                        out_interleaved[base + extra] = 0.0;
                    }
                }
            }

            if self.recording_active && self.running {
                self.telemetry.recorded_frames.fetch_add(chunk as u64, Ordering::Relaxed);
                if let Ok(mut buf) = self.pcm_free_rx.try_recv() {
                    buf.clear();
                    let max_frames = (buf.capacity() / 2).min(chunk);
                    for i in 0..max_frames {
                        buf.push((self.left[i] * master_gain).clamp(-1.0, 1.0));
                        buf.push((self.right[i] * master_gain).clamp(-1.0, 1.0));
                    }
                    if self.pcm_full_tx.try_send(buf).is_err() {
                        self.telemetry.pcm_dropped_chunks.fetch_add(1, Ordering::Relaxed);
                    }
                } else {
                    self.telemetry.pcm_dropped_chunks.fetch_add(1, Ordering::Relaxed);
                }
            }

            frame_offset += chunk;
        }

        self.telemetry.song_time_bits.store(self.song_time.to_bits(), Ordering::Relaxed);
        self.telemetry.running.store(self.running, Ordering::Relaxed);
        self.telemetry.at_end.store(self.at_end, Ordering::Relaxed);
        self.telemetry.callback_count.fetch_add(1, Ordering::Relaxed);
        self.telemetry.frames_rendered.fetch_add(total_frames as u64, Ordering::Relaxed);

        let elapsed_us = t0.elapsed().as_micros() as u64;
        let budget_us = ((total_frames as f64 / self.sample_rate) * 1_000_000.0) as u64;
        if budget_us > 0 && elapsed_us > budget_us {
            self.telemetry.overrun_count.fetch_add(1, Ordering::Relaxed);
        }
        let mut prev_max = self.telemetry.max_callback_us.load(Ordering::Relaxed);
        while elapsed_us > prev_max {
            match self.telemetry.max_callback_us.compare_exchange_weak(
                prev_max,
                elapsed_us,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(v) => prev_max = v,
            }
        }
    }
}

pub struct AudioEngine {
    _stop_tx: Sender<()>,
    pub cmd_tx: Sender<AudioCommand>,
    pub telemetry: Arc<AudioTelemetry>,
    pub pcm_free_tx: Sender<Vec<f32>>,
    pub pcm_full_rx: Receiver<Vec<f32>>,
    pub sample_rate: u32,
}

impl AudioEngine {
    pub fn start(sf2_path: &Path) -> Result<Self, String> {
        let mut sf2_file = File::open(sf2_path)
            .map_err(|e| format!("Failed to open SoundFont {}: {e}", sf2_path.display()))?;
        let soundfont = Arc::new(
            SoundFont::new(&mut sf2_file)
                .map_err(|e| format!("Failed to parse SoundFont: {e:?}"))?,
        );

        let (cmd_tx, cmd_rx) = bounded::<AudioCommand>(256);
        let (reaper_tx, reaper_rx) = bounded::<Box<ParsedSong>>(8);
        let (pcm_free_tx, pcm_free_rx) = bounded::<Vec<f32>>(PCM_POOL_COUNT);
        let (pcm_full_tx, pcm_full_rx) = bounded::<Vec<f32>>(PCM_POOL_COUNT);

        for _ in 0..PCM_POOL_COUNT {
            let _ = pcm_free_tx.send(Vec::with_capacity(PCM_CHUNK_FLOATS));
        }

        std::thread::Builder::new()
            .name("pianoroll-reaper".into())
            .spawn(move || {
                while let Ok(old_song) = reaper_rx.recv() {
                    drop(old_song);
                }
            })
            .map_err(|e| format!("reaper thread: {e}"))?;

        let (init_tx, init_rx) = bounded::<Result<(u32, Arc<AudioTelemetry>), String>>(1);
        let (stop_tx, stop_rx) = bounded::<()>(1);

        // Own the !Send cpal::Stream on a dedicated thread so AudioEngine is Send + Sync.
        std::thread::Builder::new()
            .name("pianoroll-audio-owner".into())
            .spawn(move || {
                let setup = (|| -> Result<(cpal::Stream, u32, Arc<AudioTelemetry>), String> {
                    let host = cpal::default_host();
                    let device = host
                        .default_output_device()
                        .ok_or_else(|| "No default audio output device found".to_string())?;
                    let default_cfg = device
                        .default_output_config()
                        .map_err(|e| format!("Default output config error: {e}"))?;

                    let sample_rate = default_cfg.sample_rate().0;
                    let channels = default_cfg.channels() as usize;
                    let sample_format = default_cfg.sample_format();
                    let config: cpal::StreamConfig = default_cfg.into();

                    let telemetry = Arc::new(AudioTelemetry::new(sample_rate));
                    let mut kernel = AudioKernel::new(
                        soundfont,
                        sample_rate,
                        cmd_rx,
                        reaper_tx,
                        pcm_free_rx,
                        pcm_full_tx,
                        Arc::clone(&telemetry),
                    )?;

                    let err_telemetry = Arc::clone(&telemetry);
                    let err_fn = move |_err| {
                        err_telemetry.stream_error_count.fetch_add(1, Ordering::Relaxed);
                    };

                    let mut conv_buf: Vec<f32> = vec![0.0f32; SCRATCH_FRAMES * channels.max(2)];

                    let stream = match sample_format {
                        cpal::SampleFormat::F32 => device.build_output_stream(
                            &config,
                            move |data: &mut [f32], _| {
                                kernel.render_block(data, channels);
                            },
                            err_fn,
                            None,
                        ),
                        cpal::SampleFormat::I16 => device.build_output_stream(
                            &config,
                            move |data: &mut [i16], _| {
                                let mut off = 0;
                                while off < data.len() {
                                    let n = (data.len() - off).min(conv_buf.len());
                                    kernel.render_block(&mut conv_buf[..n], channels);
                                    for i in 0..n {
                                        data[off + i] = (conv_buf[i] * 32767.0).clamp(-32768.0, 32767.0) as i16;
                                    }
                                    off += n;
                                }
                            },
                            err_fn,
                            None,
                        ),
                        cpal::SampleFormat::U16 => device.build_output_stream(
                            &config,
                            move |data: &mut [u16], _| {
                                let mut off = 0;
                                while off < data.len() {
                                    let n = (data.len() - off).min(conv_buf.len());
                                    kernel.render_block(&mut conv_buf[..n], channels);
                                    for i in 0..n {
                                        data[off + i] = ((conv_buf[i] * 0.5 + 0.5) * 65535.0).clamp(0.0, 65535.0) as u16;
                                    }
                                    off += n;
                                }
                            },
                            err_fn,
                            None,
                        ),
                        other => return Err(format!("Unsupported cpal sample format: {other:?}")),
                    }
                    .map_err(|e| format!("Failed to build cpal output stream: {e}"))?;

                    stream.play().map_err(|e| format!("Failed to start cpal stream: {e}"))?;
                    Ok((stream, sample_rate, telemetry))
                })();

                match setup {
                    Ok((stream, sr, tel)) => {
                        let _ = init_tx.send(Ok((sr, tel)));
                        let _ = stop_rx.recv();
                        drop(stream);
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| format!("audio owner thread: {e}"))?;

        let (sample_rate, telemetry) = init_rx
            .recv()
            .map_err(|_| "Audio owner thread terminated unexpectedly".to_string())??;

        Ok(Self {
            _stop_tx: stop_tx,
            cmd_tx,
            telemetry,
            pcm_free_tx,
            pcm_full_rx,
            sample_rate,
        })
    }

    pub fn send(&self, cmd: AudioCommand) {
        let _ = self.cmd_tx.try_send(cmd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::parse_midi;

    fn load_test_sf2() -> Arc<SoundFont> {
        let sf2_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/GeneralUser-GS.sf2");
        let mut f = File::open(&sf2_path).expect("GeneralUser-GS.sf2 must exist for audio tests");
        Arc::new(SoundFont::new(&mut f).expect("SF2 should parse"))
    }

    fn make_test_kernel(sr: u32) -> (AudioKernel, Sender<AudioCommand>, Arc<AudioTelemetry>) {
        let sf2 = load_test_sf2();
        let (cmd_tx, cmd_rx) = bounded(64);
        let (reaper_tx, _reaper_rx) = bounded(8);
        let (pcm_free_tx, pcm_free_rx) = bounded(16);
        let (pcm_full_tx, _pcm_full_rx) = bounded(16);
        for _ in 0..16 {
            let _ = pcm_free_tx.send(Vec::with_capacity(PCM_CHUNK_FLOATS));
        }
        let telemetry = Arc::new(AudioTelemetry::new(sr));
        let kernel = AudioKernel::new(
            sf2,
            sr,
            cmd_rx,
            reaper_tx,
            pcm_free_rx,
            pcm_full_tx,
            Arc::clone(&telemetry),
        )
        .unwrap();
        (kernel, cmd_tx, telemetry)
    }

    fn push_vlq(out: &mut Vec<u8>, mut val: u32) {
        let mut buf = [0u8; 4];
        let mut n = 0;
        buf[n] = (val & 0x7f) as u8;
        n += 1;
        val >>= 7;
        while val > 0 {
            buf[n] = ((val & 0x7f) as u8) | 0x80;
            n += 1;
            val >>= 7;
        }
        for i in (0..n).rev() {
            out.push(buf[i]);
        }
    }

    fn build_smf(ppq: u16, events: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"MThd");
        out.extend_from_slice(&6u32.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&ppq.to_be_bytes());
        let mut body = Vec::new();
        for (d, m) in events {
            push_vlq(&mut body, *d);
            body.extend_from_slice(m);
        }
        push_vlq(&mut body, 0);
        body.extend_from_slice(&[0xff, 0x2f, 0x00]);
        out.extend_from_slice(b"MTrk");
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn silent_lead_in_stays_exact_and_triggers_at_exact_sample() {
        let smf = build_smf(
            480,
            &[
                (960, vec![0x90, 60, 110]),
                (480, vec![0x80, 60, 0]),
            ],
        );
        let song = parse_midi(&smf, "leadin.mid").unwrap();
        assert!((song.notes[0].start - 1.0).abs() < 1e-6);

        let sr = 48_000u32;
        let (mut kernel, cmd_tx, _tel) = make_test_kernel(sr);
        cmd_tx.send(AudioCommand::LoadSong(Box::new(song))).unwrap();
        cmd_tx.send(AudioCommand::Play).unwrap();

        let total_frames = sr as usize * 2;
        let mut buf = vec![0.0f32; total_frames * 2];
        let mut off = 0;
        while off < buf.len() {
            let n = (buf.len() - off).min(512 * 2);
            kernel.render_block(&mut buf[off..off + n], 2);
            off += n;
        }

        let silent_end = (sr as usize * 99 / 100) * 2;
        let max_silent = buf[..silent_end].iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        assert!(max_silent < 1e-6, "Lead-in must be silent, got peak {max_silent}");

        let first_sound_frame = buf
            .chunks_exact(2)
            .position(|lr| lr[0].abs() > 1e-3 || lr[1].abs() > 1e-3)
            .expect("Note at 1.0s should produce audible sound");
        let first_sound_sec = first_sound_frame as f64 / sr as f64;
        assert!(
            (first_sound_sec - 1.0).abs() < 0.02,
            "Sound should start at 1.000s, started at {first_sound_sec:.4}s"
        );
    }

    #[test]
    fn repeated_overlapping_notes_all_produce_audio_attacks() {
        let smf = build_smf(
            480,
            &[
                (0, vec![0x90, 60, 110]),
                (240, vec![0x90, 60, 110]),
                (240, vec![0x90, 60, 110]),
                (480, vec![0x80, 60, 0]),
            ],
        );
        let song = parse_midi(&smf, "repeat.mid").unwrap();
        assert_eq!(song.notes.len(), 3);

        let sr = 48_000u32;
        let (mut kernel, cmd_tx, _tel) = make_test_kernel(sr);
        cmd_tx.send(AudioCommand::LoadSong(Box::new(song))).unwrap();
        cmd_tx.send(AudioCommand::Play).unwrap();

        let total_frames = sr as usize;
        let mut buf = vec![0.0f32; total_frames * 2];
        let mut off = 0;
        while off < buf.len() {
            let n = (buf.len() - off).min(512 * 2);
            kernel.render_block(&mut buf[off..off + n], 2);
            off += n;
        }

        for &strike_sec in &[0.02, 0.27, 0.52] {
            let s0 = (strike_sec * sr as f64) as usize * 2;
            let s1 = ((strike_sec + 0.1) * sr as f64) as usize * 2;
            let peak = buf[s0..s1].iter().map(|s| s.abs()).fold(0.0f32, f32::max);
            assert!(peak > 0.02, "Strike at {strike_sec}s should be clearly audible, peak={peak}");
        }
    }

    #[test]
    fn sustained_instrument_legato_reduces_boundary_dip_but_preserves_rests() {
        assert!(is_sustained_instrument(42));
        assert!(is_sustained_instrument(73));
        assert!(!is_sustained_instrument(0));
        assert!(!is_sustained_instrument(24));
        assert!(!is_sustained_instrument(45));
        let smf = build_smf(
            500,
            &[
                (0, vec![0xc0, 42]),
                (0, vec![0x90, 60, 100]),
                (800, vec![0x80, 60, 0]),
                (0, vec![0x90, 62, 100]),
                (800, vec![0x80, 62, 0]),
            ],
        );
        let song = parse_midi(&smf, "cello_legato.mid").unwrap();
        let sr = 48_000u32;
        let (mut kernel, cmd_tx, _tel) = make_test_kernel(sr);
        cmd_tx.send(AudioCommand::LoadSong(Box::new(song))).unwrap();
        cmd_tx.send(AudioCommand::Play).unwrap();
        let total_frames = (1.7 * sr as f64) as usize;
        let mut buf = vec![0.0f32; total_frames * 2];
        let mut off = 0;
        while off < buf.len() {
            let n = (buf.len() - off).min(512 * 2);
            kernel.render_block(&mut buf[off..off + n], 2);
            off += n;
        }
        let rms_db = |t0: f64, t1: f64| -> f64 {
            let a = (t0 * sr as f64) as usize * 2;
            let b = ((t1 * sr as f64) as usize * 2).min(buf.len());
            let sum: f64 = buf[a..b].iter().map(|&x| (x as f64) * (x as f64)).sum();
            let r = (sum / (b - a).max(1) as f64).sqrt();
            if r < 1e-6 { -120.0 } else { 20.0 * r.log10() }
        };
        let steady = 0.5 * (rms_db(0.35, 0.65) + rms_db(1.10, 1.40));
        let mut min_b = 0.0f64;
        let mut t = 0.74;
        while t <= 0.86 {
            let db = rms_db(t, t + 0.015);
            if db < min_b { min_b = db; }
            t += 0.005;
        }
        let dip = steady - min_b;
        assert!(dip < 2.5, "Connected cello boundary dip should be < 2.5 dB, got {dip:.2} dB");
    }

    fn render_song(smf: &[u8], secs: f64) -> (Vec<f32>, u32) {
        let song = parse_midi(smf, "t.mid").unwrap();
        let sr = 48_000u32;
        let (mut kernel, cmd_tx, _tel) = make_test_kernel(sr);
        cmd_tx.send(AudioCommand::LoadSong(Box::new(song))).unwrap();
        cmd_tx.send(AudioCommand::Play).unwrap();
        let mut buf = vec![0.0f32; (secs * sr as f64) as usize * 2];
        let mut off = 0;
        while off < buf.len() {
            let n = (buf.len() - off).min(1024);
            kernel.render_block(&mut buf[off..off + n], 2);
            off += n;
        }
        (buf, sr)
    }

    fn seg_db(buf: &[f32], sr: u32, t0: f64, t1: f64) -> f64 {
        let a = ((t0 * sr as f64) as usize * 2).min(buf.len());
        let b = ((t1 * sr as f64) as usize * 2).min(buf.len());
        let sum: f64 = buf[a..b].iter().map(|&x| (x as f64) * (x as f64)).sum();
        let r = (sum / (b - a).max(1) as f64).sqrt();
        if r < 1e-9 { -180.0 } else { 20.0 * r.log10() }
    }

    /// Peak-to-peak of the 20 ms level envelope after removing a 0.5 s moving average.
    fn held_p2p_db(buf: &[f32], sr: u32, t0: f64, t1: f64) -> f64 {
        let hop = 0.01;
        let mut e = Vec::new();
        let mut t = t0;
        while t + 0.02 <= t1 {
            e.push(seg_db(buf, sr, t, t + 0.02));
            t += hop;
        }
        let s = 25usize;
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for i in 0..e.len() {
            let a = i.saturating_sub(s);
            let b = (i + s + 1).min(e.len());
            let m = e[a..b].iter().sum::<f64>() / (b - a) as f64;
            lo = lo.min(e[i] - m);
            hi = hi.max(e[i] - m);
        }
        hi - lo
    }

    #[test]
    fn quiet_channel_volume_does_not_silence_notes() {
        // Girl with the Flaxen Hair drops the cello channel volume (CC 7) to 28.
        // Scaling the note velocity by that level as well pushed it below
        // rustysynth's audibility floor, so notes that began there were silent.
        let smf = build_smf(
            480,
            &[
                (0, vec![0xc0, 42]),
                (0, vec![0xb0, 7, 28]),
                (0, vec![0x90, 63, 92]),
                (1920, vec![0x80, 63, 0]),
            ],
        );
        let (buf, sr) = render_song(&smf, 1.8);
        let db = seg_db(&buf, sr, 0.5, 1.5);
        assert!(db > -70.0, "Cello note starting at CC7=28 should sound, got {db:.1} dB");
        // ...but it must still be quieter than the same note at full volume.
        let loud = build_smf(
            480,
            &[
                (0, vec![0xc0, 42]),
                (0, vec![0x90, 63, 92]),
                (1920, vec![0x80, 63, 0]),
            ],
        );
        let (lbuf, _) = render_song(&loud, 1.8);
        let ldb = seg_db(&lbuf, sr, 0.5, 1.5);
        assert!(ldb - db > 8.0 && ldb - db < 30.0, "CC7=28 should attenuate moderately: {ldb:.1} vs {db:.1} dB");
    }

    #[test]
    fn held_cello_and_flute_notes_stay_even_after_the_attack() {
        for (prog, pitch, name, max_p2p) in [
            (42u8, 75u8, "cello D#5", 5.0f64),
            (73, 61, "flute C#4", 5.0),
            (73, 75, "flute D#5", 5.0),
            // High-cello D#6 uses a pitch-shifted zone (5.22 dB vs 6.06 dB original)
            (42, 87, "cello D#6", 5.5),
        ] {
            let smf = build_smf(
                480,
                &[
                    (0, vec![0xc0, prog]),
                    (0, vec![0x90, pitch, 100]),
                    (10 * 480, vec![0x80, pitch, 0]),
                ],
            );
            let (buf, sr) = render_song(&smf, 5.0);
            let p2p = held_p2p_db(&buf, sr, 1.6, 4.8);
            assert!(p2p < max_p2p, "Held {name} should stay even (< {max_p2p:.1} dB), level ripple {p2p:.2} dB peak-to-peak");
        }
    }
}
