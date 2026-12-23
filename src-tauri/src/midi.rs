//! Standard MIDI File (SMF) parser for Pianoroll.
//!
//! Uses midly to parse Format 0 and Format 1 MIDI files, builds a tempo map
//! converting ticks to seconds, tracks sustain (CC 64), sostenuto (CC 66), and
//! soft (CC 67) pedals, pitch bend + RPN 0 range, modulation (CC 1), channel
//! volume (CC 7), expression (CC 11), and program changes.
//!
//! Overlapping repeated notes on the same (channel, pitch) are trimmed so the
//! earlier note ends at the new note's start rather than swallowing or
//! truncating the repeated note (fixing the Joplin Maple Leaf Rag bug).

use midly::{Format, MetaMessage, MidiMessage, Smf, Timing, TrackEventKind};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap};

pub const GM_INSTRUMENTS: [&str; 128] = [
    "ACOUSTIC GRAND PIANO", "BRIGHT ACOUSTIC PIANO", "ELECTRIC GRAND PIANO", "HONKY-TONK PIANO",
    "ELECTRIC PIANO 1", "ELECTRIC PIANO 2", "HARPSICHORD", "CLAVI",
    "CELESTA", "GLOCKENSPIEL", "MUSIC BOX", "VIBRAPHONE",
    "MARIMBA", "XYLOPHONE", "TUBULAR BELLS", "DULCIMER",
    "DRAWBAR ORGAN", "PERCUSSIVE ORGAN", "ROCK ORGAN", "CHURCH ORGAN",
    "REED ORGAN", "ACCORDION", "HARMONICA", "TANGO ACCORDION",
    "ACOUSTIC GUITAR (NYLON)", "ACOUSTIC GUITAR (STEEL)", "ELECTRIC GUITAR (JAZZ)", "ELECTRIC GUITAR (CLEAN)",
    "ELECTRIC GUITAR (MUTED)", "OVERDRIVEN GUITAR", "DISTORTION GUITAR", "GUITAR HARMONICS",
    "ACOUSTIC BASS", "ELECTRIC BASS (FINGER)", "ELECTRIC BASS (PICK)", "FRETLESS BASS",
    "SLAP BASS 1", "SLAP BASS 2", "SYNTH BASS 1", "SYNTH BASS 2",
    "VIOLIN", "VIOLA", "CELLO", "CONTRABASS",
    "TREMOLO STRINGS", "PIZZICATO STRINGS", "ORCHESTRAL HARP", "TIMPANI",
    "STRING ENSEMBLE 1", "STRING ENSEMBLE 2", "SYNTH STRINGS 1", "SYNTH STRINGS 2",
    "CHOIR AAHS", "VOICE OOHS", "SYNTH VOICE", "ORCHESTRA HIT",
    "TRUMPET", "TROMBONE", "TUBA", "MUTED TRUMPET",
    "FRENCH HORN", "BRASS SECTION", "SYNTH BRASS 1", "SYNTH BRASS 2",
    "SOPRANO SAX", "ALTO SAX", "TENOR SAX", "BARITONE SAX",
    "OBOE", "ENGLISH HORN", "BASSOON", "CLARINET",
    "PICCOLO", "FLUTE", "RECORDER", "PAN FLUTE",
    "BLOWN BOTTLE", "SHAKUHACHI", "WHISTLE", "OCARINA",
    "LEAD 1 (SQUARE)", "LEAD 2 (SAWTOOTH)", "LEAD 3 (CALLIOPE)", "LEAD 4 (CHIFF)",
    "LEAD 5 (CHARANG)", "LEAD 6 (VOICE)", "LEAD 7 (FIFTHS)", "LEAD 8 (BASS + LEAD)",
    "PAD 1 (NEW AGE)", "PAD 2 (WARM)", "PAD 3 (POLYSYNTH)", "PAD 4 (CHOIR)",
    "PAD 5 (BOWED)", "PAD 6 (METALLIC)", "PAD 7 (HALO)", "PAD 8 (SWEEP)",
    "FX 1 (RAIN)", "FX 2 (SOUNDTRACK)", "FX 3 (CRYSTAL)", "FX 4 (ATMOSPHERE)",
    "FX 5 (BRIGHTNESS)", "FX 6 (GOBLINS)", "FX 7 (ECHOES)", "FX 8 (SCI-FI)",
    "SITAR", "BANJO", "SHAMISEN", "KOTO",
    "KALIMBA", "BAG PIPE", "FIDDLE", "SHANAI",
    "TINKLE BELL", "AGOGO", "STEEL DRUMS", "WOODBLOCK",
    "TAIKO DRUM", "MELODIC TOM", "SYNTH DRUM", "REVERSE CYMBAL",
    "GUITAR FRET NOISE", "BREATH NOISE", "SEASHORE", "BIRD TWEET",
    "TELEPHONE RING", "HELICOPTER", "APPLAUSE", "GUNSHOT",
];

pub const DRUM_KIT_NAME: &str = "STANDARD DRUM KIT";

pub fn instrument_name(program: u8, channel: u8) -> &'static str {
    if channel == 9 {
        return DRUM_KIT_NAME;
    }
    GM_INSTRUMENTS.get(program as usize).copied().unwrap_or("ACOUSTIC GRAND PIANO")
}

#[derive(Debug, Clone, Serialize)]
pub struct NoteEvent {
    pub start: f64,
    pub duration: f64,
    pub pitch: u8,
    pub velocity: u8,
    pub track: usize,
    pub channel: u8,
    pub program: u8,
    pub bend_cents: f32,
    pub modulation: u8,
    pub level: f32,
    pub soft: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ControlKind {
    Mod,
    Level,
    Bend,
    Sustain,
    Sostenuto,
    Soft,
}

#[derive(Debug, Clone, Serialize)]
pub struct ControlEvent {
    pub time: f64,
    pub channel: u8,
    pub track: usize,
    pub kind: ControlKind,
    pub value: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PedalKind {
    Soft,
    Sostenuto,
    Sustain,
}

impl PedalKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            PedalKind::Soft => "soft",
            PedalKind::Sostenuto => "sostenuto",
            PedalKind::Sustain => "sustain",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PedalInterval {
    pub start: f64,
    pub end: f64,
    pub channel: u8,
    pub track: usize,
    pub kind: PedalKind,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrackInfo {
    pub track: usize,
    pub note_count: usize,
    pub file_instrument: String,
    pub channel: u8,
    pub pedals: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ParsedSong {
    pub name: String,
    pub format: u16,
    pub ppq: u16,
    pub song_end: f64,
    pub notes: Vec<NoteEvent>,
    pub controls: Vec<ControlEvent>,
    pub pedals: Vec<PedalInterval>,
    pub tracks: Vec<TrackInfo>,
}

#[derive(Debug, Clone)]
struct TempoPoint {
    tick: u64,
    uspq: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum RawKind {
    Tempo = 0,
    Program = 1,
    Control = 2,
    Bend = 3,
    NoteOff = 4,
    NoteOn = 5,
}

#[derive(Debug, Clone)]
struct RawEvent {
    tick: u64,
    track: usize,
    seq: usize,
    kind: RawKind,
    ch: u8,
    a: u32,
    b: u8,
}

#[derive(Debug, Clone)]
struct OpenNote {
    start: f64,
    vel: u8,
    track: usize,
    program: u8,
    bend_cents: f32,
    modulation: u8,
    level: f32,
    soft: f32,
    released: bool,
    held_sustain: bool,
    held_sostenuto: bool,
}

struct ChannelState {
    program: u8,
    sustain: bool,
    sostenuto: bool,
    soft: bool,
    cc7: u8,
    cc11: u8,
    modulation: u8,
    bend: u16,
    bend_semi: u8,
    bend_cent: u8,
    rpn_msb: u8,
    rpn_lsb: u8,
    on: HashMap<u8, OpenNote>,
    open_pedals: HashMap<PedalKind, PedalInterval>,
}

impl ChannelState {
    fn new() -> Self {
        Self {
            program: 0,
            sustain: false,
            sostenuto: false,
            soft: false,
            cc7: 100,
            cc11: 127,
            modulation: 0,
            bend: 8192,
            bend_semi: 2,
            bend_cent: 0,
            rpn_msb: 127,
            rpn_lsb: 127,
            on: HashMap::new(),
            open_pedals: HashMap::new(),
        }
    }

    fn bend_cents(&self) -> f32 {
        let range = (self.bend_semi as f32) * 100.0 + (self.bend_cent as f32);
        ((self.bend as f32) - 8192.0) / 8192.0 * range
    }

    fn level(&self) -> f32 {
        (self.cc7 as f32 / 100.0) * (self.cc11 as f32 / 127.0)
    }

    fn soft_factor(&self) -> f32 {
        if self.soft { 0.72 } else { 1.0 }
    }
}

fn sec_at(tempos: &[TempoPoint], ppq: u16, tick: u64) -> f64 {
    let mut sec = 0.0f64;
    let mut prev = 0u64;
    let mut us = 500_000u32;
    let ppq_f = ppq as f64;
    for p in tempos {
        if p.tick >= tick {
            break;
        }
        if p.tick > prev {
            sec += ((p.tick - prev) as f64) * (us as f64) / ppq_f / 1_000_000.0;
            prev = p.tick;
        }
        us = p.uspq;
    }
    sec += ((tick - prev) as f64) * (us as f64) / ppq_f / 1_000_000.0;
    sec
}

pub fn trim_overlapping_notes(notes: &mut Vec<NoteEvent>) {
    notes.sort_by(|a, b| {
        a.start
            .total_cmp(&b.start)
            .then_with(|| a.pitch.cmp(&b.pitch))
            .then_with(|| a.track.cmp(&b.track))
    });

    let mut last_for_key: HashMap<(u8, u8), usize> = HashMap::new();
    let mut keep = vec![true; notes.len()];

    for i in 0..notes.len() {
        let key = (notes[i].channel, notes[i].pitch);
        if let Some(&prev_idx) = last_for_key.get(&key) {
            let next_start = notes[i].start;
            let prev_start = notes[prev_idx].start;
            let prev_end = prev_start + notes[prev_idx].duration;
            if prev_end > next_start {
                if (next_start - prev_start) <= 0.0005 {
                    if notes[i].velocity >= notes[prev_idx].velocity {
                        keep[prev_idx] = false;
                        last_for_key.insert(key, i);
                    } else {
                        keep[i] = false;
                    }
                    continue;
                } else {
                    notes[prev_idx].duration = (next_start - prev_start).max(0.001);
                }
            }
        }
        last_for_key.insert(key, i);
    }

    if keep.iter().any(|&k| !k) {
        let mut idx = 0;
        notes.retain(|_| {
            let k = keep[idx];
            idx += 1;
            k
        });
    }
}

pub fn parse_midi(bytes: &[u8], name: &str) -> Result<ParsedSong, String> {
    let smf = Smf::parse(bytes).map_err(|e| format!("midi: {e}"))?;

    let format = match smf.header.format {
        Format::SingleTrack => 0,
        Format::Parallel => 1,
        Format::Sequential => return Err("midi: format 2 is not supported".to_string()),
    };

    let ppq = match smf.header.timing {
        Timing::Metrical(t) => {
            let v = t.as_int();
            if v == 0 {
                return Err("midi: invalid PPQ 0".to_string());
            }
            v
        }
        Timing::Timecode(_, _) => return Err("midi: SMPTE time division is not supported".to_string()),
    };

    let ntrks = smf.tracks.len();
    let mut raw: Vec<RawEvent> = Vec::new();
    let mut seq = 0usize;
    let mut max_tick = 0u64;

    for (t_idx, track) in smf.tracks.iter().enumerate() {
        let mut tick = 0u64;
        for ev in track {
            tick += ev.delta.as_int() as u64;
            if tick > max_tick {
                max_tick = tick;
            }
            match ev.kind {
                TrackEventKind::Meta(MetaMessage::EndOfTrack) => break,
                TrackEventKind::Meta(MetaMessage::Tempo(t)) => {
                    let us = t.as_int();
                    if us > 0 {
                        raw.push(RawEvent { tick, track: t_idx, seq, kind: RawKind::Tempo, ch: 0, a: us, b: 0 });
                        seq += 1;
                    }
                }
                TrackEventKind::Midi { channel, message } => {
                    let ch = channel.as_int();
                    match message {
                        MidiMessage::NoteOn { key, vel } => {
                            let k = key.as_int();
                            let v = vel.as_int();
                            if v == 0 {
                                raw.push(RawEvent { tick, track: t_idx, seq, kind: RawKind::NoteOff, ch, a: k as u32, b: 0 });
                            } else {
                                raw.push(RawEvent { tick, track: t_idx, seq, kind: RawKind::NoteOn, ch, a: k as u32, b: v });
                            }
                            seq += 1;
                        }
                        MidiMessage::NoteOff { key, .. } => {
                            raw.push(RawEvent { tick, track: t_idx, seq, kind: RawKind::NoteOff, ch, a: key.as_int() as u32, b: 0 });
                            seq += 1;
                        }
                        MidiMessage::ProgramChange { program } => {
                            raw.push(RawEvent { tick, track: t_idx, seq, kind: RawKind::Program, ch, a: program.as_int() as u32, b: 0 });
                            seq += 1;
                        }
                        MidiMessage::Controller { controller, value } => {
                            raw.push(RawEvent { tick, track: t_idx, seq, kind: RawKind::Control, ch, a: controller.as_int() as u32, b: value.as_int() });
                            seq += 1;
                        }
                        MidiMessage::PitchBend { bend } => {
                            raw.push(RawEvent { tick, track: t_idx, seq, kind: RawKind::Bend, ch, a: bend.0.as_int() as u32, b: 0 });
                            seq += 1;
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }

    raw.sort_by(|x, y| {
        x.tick
            .cmp(&y.tick)
            .then_with(|| x.kind.cmp(&y.kind))
            .then_with(|| x.seq.cmp(&y.seq))
    });

    let mut tempos = vec![TempoPoint { tick: 0, uspq: 500_000 }];
    for e in &raw {
        if e.kind == RawKind::Tempo {
            if let Some(last) = tempos.last_mut() {
                if last.tick == e.tick {
                    last.uspq = e.a;
                    continue;
                }
            }
            tempos.push(TempoPoint { tick: e.tick, uspq: e.a });
        }
    }

    let mut chs: Vec<ChannelState> = (0..16).map(|_| ChannelState::new()).collect();
    let mut notes: Vec<NoteEvent> = Vec::new();
    let mut controls: Vec<ControlEvent> = Vec::new();
    let mut pedals: Vec<PedalInterval> = Vec::new();
    let mut track_pedals: Vec<BTreeSet<PedalKind>> = (0..ntrks).map(|_| BTreeSet::new()).collect();

    let end_note = |ch_state: &mut ChannelState, ch: u8, pitch: u8, when: f64, notes: &mut Vec<NoteEvent>| {
        if let Some(open) = ch_state.on.remove(&pitch) {
            let dur = when - open.start;
            if dur > 0.0 && open.vel > 0 {
                notes.push(NoteEvent {
                    start: open.start,
                    duration: dur,
                    pitch,
                    velocity: open.vel,
                    track: open.track,
                    channel: ch,
                    program: open.program,
                    bend_cents: open.bend_cents,
                    modulation: open.modulation,
                    level: open.level,
                    soft: open.soft,
                });
            }
        }
    };

    for e in &raw {
        if e.kind == RawKind::Tempo {
            continue;
        }
        let when = sec_at(&tempos, ppq, e.tick);
        let ch = e.ch;
        let st = &mut chs[ch as usize];

        match e.kind {
            RawKind::Program => {
                st.program = (e.a as u8).min(127);
            }
            RawKind::Bend => {
                st.bend = (e.a as u16).min(16383);
                controls.push(ControlEvent {
                    time: when,
                    channel: ch,
                    track: e.track,
                    kind: ControlKind::Bend,
                    value: st.bend_cents(),
                });
            }
            RawKind::Control => {
                let cc = e.a as u8;
                let val = e.b.min(127);
                match cc {
                    1 => {
                        st.modulation = val;
                        controls.push(ControlEvent { time: when, channel: ch, track: e.track, kind: ControlKind::Mod, value: val as f32 });
                    }
                    6 => { if st.rpn_msb == 0 && st.rpn_lsb == 0 { st.bend_semi = val; } }
                    38 => { if st.rpn_msb == 0 && st.rpn_lsb == 0 { st.bend_cent = val; } }
                    7 => {
                        st.cc7 = val;
                        controls.push(ControlEvent { time: when, channel: ch, track: e.track, kind: ControlKind::Level, value: st.level() });
                    }
                    11 => {
                        st.cc11 = val;
                        controls.push(ControlEvent { time: when, channel: ch, track: e.track, kind: ControlKind::Level, value: st.level() });
                    }
                    64 => {
                        let down = val >= 64;
                        if e.track < track_pedals.len() { track_pedals[e.track].insert(PedalKind::Sustain); }
                        if down && !st.sustain {
                            st.open_pedals.insert(PedalKind::Sustain, PedalInterval { start: when, end: when, channel: ch, track: e.track, kind: PedalKind::Sustain });
                        } else if !down && st.sustain {
                            if let Some(mut p) = st.open_pedals.remove(&PedalKind::Sustain) {
                                p.end = when.max(p.start);
                                pedals.push(p);
                            }
                            let to_end: Vec<u8> = st.on.iter().filter(|(_, n)| n.released && n.held_sustain && !n.held_sostenuto).map(|(&p, _)| p).collect();
                            for p in to_end { end_note(st, ch, p, when, &mut notes); }
                        }
                        st.sustain = down;
                        controls.push(ControlEvent { time: when, channel: ch, track: e.track, kind: ControlKind::Sustain, value: if down { 127.0 } else { 0.0 } });
                    }
                    66 => {
                        let down = val >= 64;
                        if e.track < track_pedals.len() { track_pedals[e.track].insert(PedalKind::Sostenuto); }
                        if down && !st.sostenuto {
                            st.open_pedals.insert(PedalKind::Sostenuto, PedalInterval { start: when, end: when, channel: ch, track: e.track, kind: PedalKind::Sostenuto });
                            for n in st.on.values_mut() { if !n.released { n.held_sostenuto = true; } }
                        } else if !down && st.sostenuto {
                            if let Some(mut p) = st.open_pedals.remove(&PedalKind::Sostenuto) {
                                p.end = when.max(p.start);
                                pedals.push(p);
                            }
                            let to_end: Vec<u8> = st.on.iter().filter(|(_, n)| n.released && n.held_sostenuto && !(st.sustain && n.held_sustain)).map(|(&p, _)| p).collect();
                            for n in st.on.values_mut() { n.held_sostenuto = false; }
                            for p in to_end { end_note(st, ch, p, when, &mut notes); }
                        }
                        st.sostenuto = down;
                        controls.push(ControlEvent { time: when, channel: ch, track: e.track, kind: ControlKind::Sostenuto, value: if down { 127.0 } else { 0.0 } });
                    }
                    67 => {
                        let down = val >= 64;
                        if e.track < track_pedals.len() { track_pedals[e.track].insert(PedalKind::Soft); }
                        if down && !st.soft {
                            st.open_pedals.insert(PedalKind::Soft, PedalInterval { start: when, end: when, channel: ch, track: e.track, kind: PedalKind::Soft });
                        } else if !down && st.soft {
                            if let Some(mut p) = st.open_pedals.remove(&PedalKind::Soft) {
                                p.end = when.max(p.start);
                                pedals.push(p);
                            }
                        }
                        st.soft = down;
                        controls.push(ControlEvent { time: when, channel: ch, track: e.track, kind: ControlKind::Soft, value: if down { 127.0 } else { 0.0 } });
                    }
                    100 => st.rpn_lsb = val,
                    101 => st.rpn_msb = val,
                    120 | 123 => {
                        let all: Vec<u8> = st.on.keys().copied().collect();
                        for p in all { end_note(st, ch, p, when, &mut notes); }
                    }
                    _ => {}
                }
            }
            RawKind::NoteOff => {
                let pitch = (e.a as u8).min(127);
                let hold = if let Some(n) = st.on.get_mut(&pitch) {
                    n.released = true;
                    if st.sustain { n.held_sustain = true; }
                    n.held_sustain || n.held_sostenuto
                } else { false };
                if !hold { end_note(st, ch, pitch, when, &mut notes); }
            }
            RawKind::NoteOn => {
                let pitch = (e.a as u8).min(127);
                let vel = e.b.min(127);
                if st.on.contains_key(&pitch) {
                    end_note(st, ch, pitch, when, &mut notes);
                }
                st.on.insert(pitch, OpenNote {
                    start: when, vel, track: e.track, program: st.program,
                    bend_cents: st.bend_cents(), modulation: st.modulation,
                    level: st.level(), soft: st.soft_factor(),
                    released: false, held_sustain: false, held_sostenuto: false,
                });
            }
            RawKind::Tempo => {}
        }
    }

    let end_sec = sec_at(&tempos, ppq, max_tick);
    for (ch_idx, st) in chs.iter_mut().enumerate() {
        let remaining: Vec<u8> = st.on.keys().copied().collect();
        for p in remaining { end_note(st, ch_idx as u8, p, end_sec, &mut notes); }
        for (_, mut ped) in st.open_pedals.drain() {
            ped.end = end_sec.max(ped.start);
            pedals.push(ped);
        }
    }

    trim_overlapping_notes(&mut notes);
    controls.sort_by(|a, b| a.time.total_cmp(&b.time));
    pedals.sort_by(|a, b| a.start.total_cmp(&b.start));

    let song_end = notes.iter().map(|n| n.start + n.duration).fold(0.0f64, f64::max);

    let mut track_counts = vec![0usize; ntrks];
    let mut track_first_prog: Vec<Option<u8>> = vec![None; ntrks];
    let mut track_first_ch: Vec<Option<u8>> = vec![None; ntrks];
    for n in &notes {
        if n.track < ntrks {
            track_counts[n.track] += 1;
            if track_first_prog[n.track].is_none() { track_first_prog[n.track] = Some(n.program); }
            if track_first_ch[n.track].is_none() { track_first_ch[n.track] = Some(n.channel); }
        }
    }

    let mut tracks = Vec::with_capacity(ntrks);
    for t in 0..ntrks {
        let ch = track_first_ch[t].unwrap_or(0);
        let prog = track_first_prog[t].unwrap_or(0);
        let pnames: Vec<String> = track_pedals[t].iter().map(|k| k.as_str().to_string()).collect();
        tracks.push(TrackInfo {
            track: t,
            note_count: track_counts[t],
            file_instrument: instrument_name(prog, ch).to_string(),
            channel: ch,
            pedals: pnames,
        });
    }

    Ok(ParsedSong { name: name.to_string(), format, ppq, song_end, notes, controls, pedals, tracks })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        for i in (0..n).rev() { out.push(buf[i]); }
    }

    pub fn build_smf(format: u16, ppq: u16, tracks: &[Vec<(u32, Vec<u8>)>]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"MThd");
        out.extend_from_slice(&6u32.to_be_bytes());
        out.extend_from_slice(&format.to_be_bytes());
        out.extend_from_slice(&(tracks.len() as u16).to_be_bytes());
        out.extend_from_slice(&ppq.to_be_bytes());
        for trk in tracks {
            let mut body = Vec::new();
            for (delta, msg) in trk {
                push_vlq(&mut body, *delta);
                body.extend_from_slice(msg);
            }
            push_vlq(&mut body, 0);
            body.extend_from_slice(&[0xff, 0x2f, 0x00]);
            out.extend_from_slice(b"MTrk");
            out.extend_from_slice(&(body.len() as u32).to_be_bytes());
            out.extend_from_slice(&body);
        }
        out
    }

    #[test]
    fn parses_tempo_map_accurately() {
        let bytes = build_smf(0, 480, &[vec![
            (0, vec![0x90, 60, 100]),
            (480, vec![0x80, 60, 0]),
            (0, vec![0xff, 0x51, 0x03, 0x0f, 0x42, 0x40]),
            (0, vec![0x90, 64, 90]),
            (480, vec![0x80, 64, 0]),
        ]]);
        let song = parse_midi(&bytes, "tempo_test.mid").unwrap();
        assert_eq!(song.notes.len(), 2);
        assert!((song.notes[0].start - 0.0).abs() < 1e-6);
        assert!((song.notes[0].duration - 0.5).abs() < 1e-6);
        assert!((song.notes[1].start - 0.5).abs() < 1e-6);
        assert!((song.notes[1].duration - 1.0).abs() < 1e-6);
        assert!((song.song_end - 1.5).abs() < 1e-6);
    }

    #[test]
    fn overlapping_repeated_notes_are_trimmed_not_swallowed() {
        let bytes = build_smf(0, 480, &[vec![
            (0, vec![0x90, 60, 100]),
            (240, vec![0x90, 60, 105]),
            (240, vec![0x90, 60, 110]),
            (480, vec![0x80, 60, 0]),
        ]]);
        let song = parse_midi(&bytes, "maple_overlap.mid").unwrap();
        assert_eq!(song.notes.len(), 3, "All 3 repeated notes must be preserved");
        assert!((song.notes[0].start - 0.0).abs() < 1e-6);
        assert!((song.notes[0].duration - 0.25).abs() < 1e-6);
        assert!((song.notes[1].start - 0.25).abs() < 1e-6);
        assert!((song.notes[1].duration - 0.25).abs() < 1e-6);
        assert!((song.notes[2].start - 0.50).abs() < 1e-6);
        assert!((song.notes[2].duration - 0.50).abs() < 1e-6);
    }

    #[test]
    fn sustain_and_soft_pedals_work_and_produce_intervals() {
        let bytes = build_smf(0, 480, &[vec![
            (0, vec![0xb0, 64, 127]),
            (0, vec![0xb0, 67, 127]),
            (0, vec![0x90, 60, 100]),
            (240, vec![0x80, 60, 0]),
            (720, vec![0xb0, 64, 0]),
            (0, vec![0xb0, 67, 0]),
        ]]);
        let song = parse_midi(&bytes, "pedals.mid").unwrap();
        assert_eq!(song.notes.len(), 1);
        assert!((song.notes[0].duration - 1.0).abs() < 1e-6);
        assert!((song.notes[0].soft - 0.72).abs() < 1e-4);
        assert_eq!(song.pedals.len(), 2);
    }

    #[test]
    fn parses_bundled_rvalkyri_without_overlaps() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let rvalk = root.join("assets/midi/classical/rvalkyri.mid");
        let bytes = std::fs::read(&rvalk).expect("rvalkyri.mid should exist");
        let song = parse_midi(&bytes, "rvalkyri.mid").expect("rvalkyri.mid should parse");
        assert!(song.notes.len() > 2000);
        assert!(song.song_end > 60.0);
        let mut by_key: HashMap<(u8, u8), Vec<(f64, f64)>> = HashMap::new();
        for n in &song.notes {
            by_key.entry((n.channel, n.pitch)).or_default().push((n.start, n.start + n.duration));
        }
        for ((ch, pitch), spans) in by_key {
            for w in spans.windows(2) {
                assert!(w[0].1 <= w[1].0 + 1e-6, "Overlap on ch={ch} pitch={pitch}");
            }
        }
    }
}
