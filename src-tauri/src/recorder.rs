//! MP3 / MP4 recording coordinator.
//!
//! Audio is tapped directly from the Rust audio callback via a lock-free
//! recycled buffer pool into audio.wav. Because the Rust synth renders
//! continuously from sample 0 (even during silent lead-ins), the WAV file has
//! exact silence before the first note with zero AudioContext suspension drift.
//!
//! Video captures whole-window JPEGs via capture::capture_window_jpeg, stamping
//! each frame with the exact Rust audio clock (recorded_frames / sample_rate)
//! so video and audio stay locked in sync across silent intros and pauses.

use crate::audio::{AudioCommand, AudioEngine};
use crate::capture;
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::WebviewWindow;

#[derive(Debug, Clone, Serialize)]
pub struct RecordFinishResult {
    pub ok: bool,
    pub mode: Option<String>,
    pub name: Option<String>,
    pub recorded_sec: f64,
    pub frames: usize,
    pub bytes: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReadyRecording {
    pub file: PathBuf,
    pub mode: String,
    pub name: String,
}

#[derive(Debug, Clone)]
struct VideoFrame {
    file: String,
    t: f64,
    width: u32,
    height: u32,
}

struct ActiveSession {
    mode: String,
    dir: PathBuf,
    song_name: String,
    wav_path: PathBuf,
    stop_flag: Arc<AtomicBool>,
    paused_flag: Arc<AtomicBool>,
    wav_thread: Option<JoinHandle<Result<u64, String>>>,
    video_thread: Option<JoinHandle<Vec<VideoFrame>>>,
}

pub struct RecorderManager {
    session: Mutex<Option<ActiveSession>>,
    ready: Mutex<Option<ReadyRecording>>,
}

impl RecorderManager {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(None),
            ready: Mutex::new(None),
        }
    }

    pub fn start(
        &self,
        mode: String,
        song_name: String,
        audio: &AudioEngine,
        window: WebviewWindow,
    ) -> Result<(), String> {
        self.discard(audio);
        self.clear_ready();

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let dir = std::env::temp_dir()
            .join("pianoroll-tauri-recordings")
            .join(format!("take-{ts}"));
        fs::create_dir_all(&dir).map_err(|e| format!("create temp dir: {e}"))?;

        let wav_path = dir.join("audio.wav");
        let sr = audio.sample_rate;

        // Drain any stale chunks from previous sessions
        while let Ok(buf) = audio.pcm_full_rx.try_recv() {
            let _ = audio.pcm_free_tx.try_send(buf);
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let paused_flag = Arc::new(AtomicBool::new(false));

        // Spawn WAV writer thread consuming recycled PCM buffers from the audio callback
        let wav_stop = Arc::clone(&stop_flag);
        let pcm_rx = audio.pcm_full_rx.clone();
        let pcm_free = audio.pcm_free_tx.clone();
        let wav_path_clone = wav_path.clone();

        let wav_thread = std::thread::Builder::new()
            .name("pianoroll-wav-writer".into())
            .spawn(move || -> Result<u64, String> {
                let spec = hound::WavSpec {
                    channels: 2,
                    sample_rate: sr,
                    bits_per_sample: 16,
                    sample_format: hound::SampleFormat::Int,
                };
                let mut writer = hound::WavWriter::create(&wav_path_clone, spec)
                    .map_err(|e| format!("WavWriter create: {e}"))?;
                let mut frames_written = 0u64;

                loop {
                    match pcm_rx.recv_timeout(Duration::from_millis(20)) {
                        Ok(buf) => {
                            for &sample in &buf {
                                let s16 = (sample * 32767.0).clamp(-32768.0, 32767.0) as i16;
                                writer.write_sample(s16).map_err(|e| format!("wav write: {e}"))?;
                            }
                            frames_written += (buf.len() / 2) as u64;
                            let _ = pcm_free.try_send(buf);
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                            if wav_stop.load(Ordering::Relaxed) {
                                // Drain any last remaining buffers
                                while let Ok(buf) = pcm_rx.try_recv() {
                                    for &sample in &buf {
                                        let s16 = (sample * 32767.0).clamp(-32768.0, 32767.0) as i16;
                                        writer.write_sample(s16).map_err(|e| format!("wav write: {e}"))?;
                                    }
                                    frames_written += (buf.len() / 2) as u64;
                                    let _ = pcm_free.try_send(buf);
                                }
                                break;
                            }
                        }
                        Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
                    }
                }
                writer.finalize().map_err(|e| format!("wav finalize: {e}"))?;
                Ok(frames_written)
            })
            .map_err(|e| format!("spawn wav thread: {e}"))?;

        // Tell the audio callback to begin tapping PCM samples from frame 0
        audio.send(AudioCommand::RecordingStart);

        // If video mode, spawn whole-window snapshot capture thread stamped by Rust audio clock
        let video_thread = if mode == "video" {
            let v_stop = Arc::clone(&stop_flag);
            let v_paused = Arc::clone(&paused_flag);
            let telemetry = Arc::clone(&audio.telemetry);
            let v_dir = dir.clone();

            Some(
                std::thread::Builder::new()
                    .name("pianoroll-video-capture".into())
                    .spawn(move || -> Vec<VideoFrame> {
                        let mut frames = Vec::new();
                        let mut count = 0usize;
                        // 30 fps, matching the Electron 1.2.1 recorder (which outputs 30 fps).
                        // Each native snapshot takes ~15 ms on an M-series Mac, so the
                        // schedule is anchored to a fixed clock rather than sleeping a
                        // fixed amount after each capture.
                        let target_interval = Duration::from_nanos(33_333_333);
                        let sched_t0 = std::time::Instant::now();
                        let mut slot: u32 = 0;
                        while !v_stop.load(Ordering::Relaxed) {
                            if !v_paused.load(Ordering::Relaxed) && telemetry.running.load(Ordering::Relaxed) {
                                let t = telemetry.recorded_sec();
                                let fname = format!("f{count:06}.jpg");
                                let fpath = v_dir.join(&fname);
                                if let Ok(cap) = capture::capture_window_jpeg(&window, fpath) {
                                    if cap.width > 0 && cap.height > 0 {
                                        frames.push(VideoFrame {
                                            file: fname,
                                            t,
                                            width: cap.width,
                                            height: cap.height,
                                        });
                                        count += 1;
                                    }
                                }
                            }
                            slot += 1;
                            let next = sched_t0 + target_interval * slot;
                            let now = std::time::Instant::now();
                            if next > now {
                                std::thread::sleep(next - now);
                            } else if now - next > target_interval * 4 {
                                // Fell well behind (slow capture): resync the schedule.
                                slot = ((now - sched_t0).as_nanos() / target_interval.as_nanos()) as u32;
                            }
                        }
                        frames
                    })
                    .map_err(|e| format!("spawn video thread: {e}"))?,
            )
        } else {
            None
        };

        let mut guard = self.session.lock().unwrap();
        *guard = Some(ActiveSession {
            mode,
            dir,
            song_name,
            wav_path,
            stop_flag,
            paused_flag,
            wav_thread: Some(wav_thread),
            video_thread,
        });
        Ok(())
    }

    pub fn pause(&self, audio: &AudioEngine) {
        audio.send(AudioCommand::RecordingPause);
        if let Some(s) = self.session.lock().unwrap().as_ref() {
            s.paused_flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn resume(&self, audio: &AudioEngine) {
        if let Some(s) = self.session.lock().unwrap().as_ref() {
            s.paused_flag.store(false, Ordering::Relaxed);
        }
        audio.send(AudioCommand::RecordingResume);
    }

    pub fn discard(&self, audio: &AudioEngine) {
        audio.send(AudioCommand::RecordingStop);
        let sess = self.session.lock().unwrap().take();
        if let Some(mut s) = sess {
            s.stop_flag.store(true, Ordering::Relaxed);
            if let Some(h) = s.video_thread.take() {
                let _ = h.join();
            }
            if let Some(h) = s.wav_thread.take() {
                let _ = h.join();
            }
            let _ = fs::remove_dir_all(&s.dir);
        }
    }

    pub fn clear_ready(&self) {
        if let Some(r) = self.ready.lock().unwrap().take() {
            if let Some(parent) = r.file.parent() {
                let _ = fs::remove_dir_all(parent);
            }
        }
    }

    pub fn finish(&self, audio: &AudioEngine) -> RecordFinishResult {
        audio.send(AudioCommand::RecordingStop);
        let recorded_sec = audio.telemetry.recorded_sec();

        let sess = match self.session.lock().unwrap().take() {
            Some(s) => s,
            None => {
                return RecordFinishResult {
                    ok: false,
                    mode: None,
                    name: None,
                    recorded_sec: 0.0,
                    frames: 0,
                    bytes: 0,
                    error: Some("No recording in progress.".into()),
                };
            }
        };

        sess.stop_flag.store(true, Ordering::Relaxed);
        let frames = match sess.video_thread {
            Some(h) => h.join().unwrap_or_default(),
            None => Vec::new(),
        };
        let wav_res = match sess.wav_thread {
            Some(h) => h.join().unwrap_or_else(|_| Err("wav writer panicked".into())),
            None => Err("wav writer missing".into()),
        };

        let wav_frames = match wav_res {
            Ok(n) if n > 0 => n,
            Ok(_) => {
                let _ = fs::remove_dir_all(&sess.dir);
                return RecordFinishResult {
                    ok: false,
                    mode: Some(sess.mode),
                    name: None,
                    recorded_sec,
                    frames: frames.len(),
                    bytes: 0,
                    error: Some("No audio was captured.".into()),
                };
            }
            Err(e) => {
                let _ = fs::remove_dir_all(&sess.dir);
                return RecordFinishResult {
                    ok: false,
                    mode: Some(sess.mode),
                    name: None,
                    recorded_sec,
                    frames: frames.len(),
                    bytes: 0,
                    error: Some(e),
                };
            }
        };

        let exact_audio_sec = wav_frames as f64 / audio.sample_rate.max(1) as f64;
        let out_name = default_file_name(&sess.song_name, &sess.mode);
        let out_file = sess.dir.join(&out_name);

        let ffmpeg = match find_ffmpeg() {
            Some(p) => p,
            None => {
                let _ = fs::remove_dir_all(&sess.dir);
                return RecordFinishResult {
                    ok: false,
                    mode: Some(sess.mode),
                    name: None,
                    recorded_sec: exact_audio_sec,
                    frames: frames.len(),
                    bytes: 0,
                    error: Some("FFmpeg binary not found.".into()),
                };
            }
        };

        let args: Vec<String> = if sess.mode == "audio" {
            vec![
                "-hide_banner".into(),
                "-nostdin".into(),
                "-y".into(),
                "-i".into(),
                sess.wav_path.to_string_lossy().into(),
                "-vn".into(),
                "-c:a".into(),
                "libmp3lame".into(),
                "-b:a".into(),
                "192k".into(),
                out_file.to_string_lossy().into(),
            ]
        } else {
            if frames.is_empty() {
                let _ = fs::remove_dir_all(&sess.dir);
                return RecordFinishResult {
                    ok: false,
                    mode: Some(sess.mode),
                    name: None,
                    recorded_sec: exact_audio_sec,
                    frames: 0,
                    bytes: 0,
                    error: Some("No video frames were captured.".into()),
                };
            }
            let (w, h) = most_common_even_size(&frames);
            let concat_path = sess.dir.join("frames.ffconcat");
            let concat_text = build_ffconcat(&frames, exact_audio_sec);
            if let Err(e) = fs::write(&concat_path, concat_text) {
                let _ = fs::remove_dir_all(&sess.dir);
                return RecordFinishResult {
                    ok: false,
                    mode: Some(sess.mode),
                    name: None,
                    recorded_sec: exact_audio_sec,
                    frames: frames.len(),
                    bytes: 0,
                    error: Some(format!("write ffconcat: {e}")),
                };
            }
            let vf = format!(
                "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:black,fps=30,format=yuv420p"
            );
            vec![
                "-hide_banner".into(),
                "-nostdin".into(),
                "-y".into(),
                "-f".into(),
                "concat".into(),
                "-safe".into(),
                "0".into(),
                "-i".into(),
                concat_path.to_string_lossy().into(),
                "-i".into(),
                sess.wav_path.to_string_lossy().into(),
                "-vf".into(),
                vf,
                "-vsync".into(),
                "vfr".into(),
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "veryfast".into(),
                "-crf".into(),
                "20".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-c:a".into(),
                "aac".into(),
                "-b:a".into(),
                "192k".into(),
                "-movflags".into(),
                "+faststart".into(),
                "-shortest".into(),
                out_file.to_string_lossy().into(),
            ]
        };

        let mut cmd = Command::new(&ffmpeg);
        cmd.args(&args);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }

        let output = match cmd.output() {
            Ok(o) => o,
            Err(e) => {
                let _ = fs::remove_dir_all(&sess.dir);
                return RecordFinishResult {
                    ok: false,
                    mode: Some(sess.mode),
                    name: None,
                    recorded_sec: exact_audio_sec,
                    frames: frames.len(),
                    bytes: 0,
                    error: Some(format!("Failed to run ffmpeg: {e}")),
                };
            }
        };

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let tail = stderr.chars().rev().take(1200).collect::<String>().chars().rev().collect::<String>();
            let _ = fs::remove_dir_all(&sess.dir);
            return RecordFinishResult {
                ok: false,
                mode: Some(sess.mode),
                name: None,
                recorded_sec: exact_audio_sec,
                frames: frames.len(),
                bytes: 0,
                error: Some(format!("ffmpeg exited with {}: {tail}", output.status)),
            };
        }

        // Remove intermediate JPEGs and WAV to save disk space
        for f in &frames {
            let _ = fs::remove_file(sess.dir.join(&f.file));
        }
        let _ = fs::remove_file(&sess.wav_path);

        let bytes = fs::metadata(&out_file).map(|m| m.len()).unwrap_or(0);
        self.clear_ready();
        *self.ready.lock().unwrap() = Some(ReadyRecording {
            file: out_file,
            mode: sess.mode.clone(),
            name: out_name.clone(),
        });

        RecordFinishResult {
            ok: true,
            mode: Some(sess.mode),
            name: Some(out_name),
            recorded_sec: exact_audio_sec,
            frames: frames.len(),
            bytes,
            error: None,
        }
    }

    pub fn ready_info(&self) -> Option<ReadyRecording> {
        self.ready.lock().unwrap().clone()
    }

    pub fn copy_ready_to(&self, dest: &Path) -> Result<String, String> {
        let ready = self
            .ready
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "No recording is ready.".to_string())?;
        fs::copy(&ready.file, dest).map_err(|e| format!("Failed to save recording: {e}"))?;
        Ok(dest.to_string_lossy().to_string())
    }
}

fn safe_file_stem(name: &str) -> String {
    let trimmed = name
        .trim()
        .trim_end_matches(|c| c == ' ')
        .to_string();
    let lower = trimmed.to_lowercase();
    let stem = if lower.ends_with(".mid") {
        &trimmed[..trimmed.len() - 4]
    } else if lower.ends_with(".midi") {
        &trimmed[..trimmed.len() - 5]
    } else if lower.ends_with(".kar") || lower.ends_with(".smf") {
        &trimmed[..trimmed.len() - 4]
    } else {
        &trimmed
    };
    let mut out = String::new();
    for ch in stem.chars() {
        if matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || (ch as u32) < 32 {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    let clean: String = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        "pianoroll".to_string()
    } else {
        clean.chars().take(120).collect()
    }
}

fn default_file_name(song_name: &str, mode: &str) -> String {
    let ext = if mode == "audio" { "mp3" } else { "mp4" };
    format!("{}.{ext}", safe_file_stem(song_name))
}

fn most_common_even_size(frames: &[VideoFrame]) -> (u32, u32) {
    let mut counts: HashMap<(u32, u32), usize> = HashMap::new();
    for f in frames {
        *counts.entry((f.width, f.height)).or_insert(0) += 1;
    }
    let (w, h) = counts
        .into_iter()
        .max_by_key(|&(_, c)| c)
        .map(|(k, _)| k)
        .unwrap_or((1280, 800));
    let ew = (w & !1).max(2);
    let eh = (h & !1).max(2);
    (ew, eh)
}

fn build_ffconcat(frames: &[VideoFrame], end_sec: f64) -> String {
    let mut lines = vec!["ffconcat version 1.0".to_string()];
    for i in 0..frames.len() {
        let next_t = if i + 1 < frames.len() {
            frames[i + 1].t
        } else {
            end_sec
        };
        let dur = (next_t - frames[i].t).max(0.01);
        lines.push(format!("file '{}'", frames[i].file));
        lines.push(format!("duration {dur:.4}"));
    }
    if let Some(last) = frames.last() {
        lines.push(format!("file '{}'", last.file));
    }
    lines.join("\n") + "\n"
}

fn find_ffmpeg() -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") { "ffmpeg.exe" } else { "ffmpeg" };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sidecar = dir.join(exe_name);
            if sidecar.exists() {
                return Some(sidecar);
            }
            // In dev builds, check src-tauri/binaries/ffmpeg-*
            if let Some(entries) = dir
                .parent()
                .and_then(|p| p.parent())
                .and_then(|p| fs::read_dir(p.join("binaries")).ok())
            {
                for e in entries.flatten() {
                    let p = e.path();
                    if p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with("ffmpeg-"))
                        .unwrap_or(false)
                    {
                        return Some(p);
                    }
                }
            }
        }
    }
    // Fallback to PATH (e.g., Homebrew ffmpeg in dev)
    Some(PathBuf::from(exe_name))
}
