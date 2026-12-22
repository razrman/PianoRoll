pub mod audio;
pub mod capture;
pub mod midi;
pub mod recorder;

use audio::{AudioCommand, AudioEngine, AudioStats};
use midi::{parse_midi, ParsedSong};
use recorder::{RecordFinishResult, RecorderManager};
use std::fs;
use std::path::{Path, PathBuf};
use tauri::menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

struct AppState {
    audio: AudioEngine,
    recorder: RecorderManager,
    midi_root: PathBuf,
}

fn resolve_resource_path(app: &AppHandle, rel: &str, dev_fallback: &str) -> PathBuf {
    if let Ok(res_dir) = app.path().resource_dir() {
        let candidate = res_dir.join(rel);
        if candidate.exists() {
            return candidate;
        }
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let p1 = manifest_dir.join(dev_fallback);
    if p1.exists() {
        return p1;
    }
    manifest_dir.parent().unwrap_or(manifest_dir).join(dev_fallback)
}

fn sanitize_slug(s: &str) -> Result<&str, String> {
    if s.is_empty() || s.contains("..") || s.contains('/') || s.contains('\\') {
        return Err("Invalid folder name".to_string());
    }
    Ok(s)
}

fn sanitize_filename(s: &str) -> Result<&str, String> {
    if s.is_empty() || s.contains("..") || s.contains('/') || s.contains('\\') {
        return Err("Invalid file name".to_string());
    }
    Ok(s)
}

#[tauri::command]
fn list_library(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let p = state.midi_root.join("manifest.json");
    let text = fs::read_to_string(&p).map_err(|e| format!("missing manifest {}: {e}", p.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("invalid manifest: {e}"))
}

#[tauri::command]
fn list_folder(slug: String, state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let slug = sanitize_slug(&slug)?;
    let p = state.midi_root.join(slug).join("manifest.json");
    let text = fs::read_to_string(&p).map_err(|e| format!("missing folder manifest {}: {e}", p.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("invalid folder manifest: {e}"))
}

#[tauri::command]
fn load_library_song(slug: String, name: String, state: State<'_, AppState>) -> Result<ParsedSong, String> {
    let slug = sanitize_slug(&slug)?;
    let name = sanitize_filename(&name)?;
    let p = state.midi_root.join(slug).join(name);
    let bytes = fs::read(&p).map_err(|e| format!("could not read {name}: {e}"))?;
    let song = parse_midi(&bytes, name)?;
    state.audio.send(AudioCommand::LoadSong(Box::new(song.clone())));
    Ok(song)
}

#[tauri::command]
fn load_midi_bytes(bytes: Vec<u8>, name: String, state: State<'_, AppState>) -> Result<ParsedSong, String> {
    let song = parse_midi(&bytes, &name)?;
    state.audio.send(AudioCommand::LoadSong(Box::new(song.clone())));
    Ok(song)
}

#[tauri::command]
fn load_midi_path(path: String, state: State<'_, AppState>) -> Result<ParsedSong, String> {
    let p = PathBuf::from(&path);
    let name = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("song.mid")
        .to_string();
    let bytes = fs::read(&p).map_err(|e| format!("could not read {name}: {e}"))?;
    let song = parse_midi(&bytes, &name)?;
    state.audio.send(AudioCommand::LoadSong(Box::new(song.clone())));
    Ok(song)
}

#[tauri::command]
async fn open_midi_dialog(app: AppHandle, state: State<'_, AppState>) -> Result<Option<ParsedSong>, String> {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.dialog()
        .file()
        .add_filter("MIDI Files", &["mid", "midi", "kar"])
        .pick_file(move |file_path| {
            let _ = tx.send(file_path);
        });
    let chosen = rx.recv().map_err(|_| "Dialog closed".to_string())?;
    let Some(fp) = chosen else { return Ok(None); };
    let path = fp.into_path().map_err(|e| format!("Invalid file path: {e}"))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("song.mid")
        .to_string();
    let bytes = fs::read(&path).map_err(|e| format!("could not read {name}: {e}"))?;
    let song = parse_midi(&bytes, &name)?;
    state.audio.send(AudioCommand::LoadSong(Box::new(song.clone())));
    Ok(Some(song))
}

#[tauri::command]
fn playback_play(state: State<'_, AppState>) {
    state.audio.send(AudioCommand::Play);
}

#[tauri::command]
fn playback_pause(state: State<'_, AppState>) {
    state.audio.send(AudioCommand::Pause);
}

#[tauri::command]
fn playback_stop(state: State<'_, AppState>) {
    state.audio.send(AudioCommand::Stop);
}

#[tauri::command]
fn playback_seek(time: f64, state: State<'_, AppState>) {
    state.audio.send(AudioCommand::Seek(time));
}

#[tauri::command]
fn set_tempo_scale(scale: f64, state: State<'_, AppState>) {
    state.audio.send(AudioCommand::SetTempoScale(scale));
}

#[tauri::command]
fn set_volume(volume: u8, state: State<'_, AppState>) {
    state.audio.send(AudioCommand::SetVolume(volume));
}

#[tauri::command]
fn set_reverb(enabled: bool, level: u8, state: State<'_, AppState>) {
    state.audio.send(AudioCommand::SetReverb(enabled, level));
}

#[tauri::command]
fn set_vibrato(enabled: bool, depth: u8, state: State<'_, AppState>) {
    state.audio.send(AudioCommand::SetVibrato(enabled, depth));
}

#[tauri::command]
fn set_instrument(program: Option<u8>, state: State<'_, AppState>) {
    state.audio.send(AudioCommand::SetInstrument(program));
}

#[tauri::command]
fn set_track_instrument(track: usize, program: Option<u8>, state: State<'_, AppState>) {
    state.audio.send(AudioCommand::SetTrackInstrument(track, program));
}

#[tauri::command]
fn key_note_on(program: u8, pitch: u8, velocity: u8, state: State<'_, AppState>) {
    state.audio.send(AudioCommand::KeyNoteOn { program, pitch, velocity });
}

#[tauri::command]
fn key_note_off(pitch: u8, state: State<'_, AppState>) {
    state.audio.send(AudioCommand::KeyNoteOff { pitch });
}

#[tauri::command]
fn get_audio_stats(state: State<'_, AppState>) -> AudioStats {
    state.audio.telemetry.snapshot()
}

#[tauri::command]
fn record_start(
    mode: String,
    song_name: String,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<(), String> {
    state.recorder.start(mode, song_name, &state.audio, window)
}

#[tauri::command]
fn record_pause(state: State<'_, AppState>) {
    state.recorder.pause(&state.audio);
}

#[tauri::command]
fn record_resume(state: State<'_, AppState>) {
    state.recorder.resume(&state.audio);
}

#[tauri::command]
fn record_discard(state: State<'_, AppState>) {
    state.recorder.discard(&state.audio);
}

#[tauri::command]
fn record_clear(state: State<'_, AppState>) {
    state.recorder.discard(&state.audio);
    state.recorder.clear_ready();
}

#[tauri::command]
async fn record_finish(state: State<'_, AppState>) -> Result<RecordFinishResult, String> {
    Ok(state.recorder.finish(&state.audio))
}

#[tauri::command]
async fn record_save(app: AppHandle, state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let Some(ready) = state.recorder.ready_info() else {
        return Ok(serde_json::json!({ "ok": false, "error": "No recording is ready." }));
    };

    if let Ok(target) = std::env::var("PIANOROLL_SAVE_TO") {
        if !target.is_empty() {
            let p = state.recorder.copy_ready_to(Path::new(&target))?;
            return Ok(serde_json::json!({ "ok": true, "path": p, "defaultName": ready.name }));
        }
    }

    let ext = if ready.mode == "audio" { "mp3" } else { "mp4" };
    let filter_name = if ext == "mp3" { "MP3 Audio" } else { "MP4 Video" };
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.dialog()
        .file()
        .set_file_name(&ready.name)
        .add_filter(filter_name, &[ext])
        .save_file(move |fp| {
            let _ = tx.send(fp);
        });
    let chosen = rx.recv().map_err(|_| "Save dialog closed".to_string())?;
    let Some(fp) = chosen else {
        return Ok(serde_json::json!({ "ok": false, "canceled": true }));
    };
    let mut path = fp.into_path().map_err(|e| format!("Invalid save path: {e}"))?;
    let has_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case(ext))
        .unwrap_or(false);
    if !has_ext {
        path.set_extension(ext);
    }
    let saved = state.recorder.copy_ready_to(&path)?;
    Ok(serde_json::json!({ "ok": true, "path": saved }))
}

#[tauri::command]
async fn take_screenshot(window: WebviewWindow, out_path: String) -> Result<String, String> {
    let p = PathBuf::from(&out_path);
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    tauri::async_runtime::spawn_blocking(move || {
        capture::capture_window_jpeg(&window, p)?;
        Ok::<String, String>(out_path)
    })
    .await
    .map_err(|e| format!("screenshot task failed: {e}"))?
}

#[tauri::command]
fn get_launch_config() -> serde_json::Value {
    let verify = std::env::var("PIANOROLL_VERIFY").unwrap_or_default();
    let out_dir = std::env::var("PIANOROLL_OUT_DIR").unwrap_or_default();
    let cli_midi = std::env::args()
        .skip(1)
        .find(|a| {
            let l = a.to_lowercase();
            (l.ends_with(".mid") || l.ends_with(".midi") || l.ends_with(".kar")) && Path::new(a).exists()
        })
        .unwrap_or_default();
    serde_json::json!({
        "verify": verify,
        "outDir": out_dir,
        "cliMidi": cli_midi,
    })
}

#[tauri::command]
fn write_verify_report(path: String, contents: String) -> Result<(), String> {
    if std::env::var("PIANOROLL_VERIFY").unwrap_or_default().is_empty() {
        return Err("Not in verify mode".into());
    }
    let p = PathBuf::from(&path);
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(&p, contents).map_err(|e| format!("write report: {e}"))
}

#[tauri::command]
fn exit_app(app: AppHandle) {
    if !std::env::var("PIANOROLL_VERIFY").unwrap_or_default().is_empty() {
        app.exit(0);
    }
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let handle = app.handle();
            let sf2_path = resolve_resource_path(handle, "GeneralUser-GS.sf2", "resources/GeneralUser-GS.sf2");
            let midi_root = resolve_resource_path(handle, "assets/midi", "assets/midi");

            let audio = AudioEngine::start(&sf2_path)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;

            app.manage(AppState {
                audio,
                recorder: RecorderManager::new(),
                midi_root,
            });

            // Build native application menu matching 1.2.1 shortcuts
            let open_item = MenuItemBuilder::with_id("open", "Open MIDI…")
                .accelerator("CmdOrCtrl+O")
                .build(app)?;
            let about_item = MenuItemBuilder::with_id("about", "About Pianoroll").build(app)?;
            let file_menu = SubmenuBuilder::new(app, "File")
                .item(&open_item)
                .separator()
                .item(&PredefinedMenuItem::close_window(app, None)?)
                .build()?;

            let toggle_item = MenuItemBuilder::with_id("toggle", "Play / Pause")
                .accelerator("Space")
                .build(app)?;
            let stop_item = MenuItemBuilder::with_id("stop", "Stop")
                .accelerator("Escape")
                .build(app)?;
            let back_item = MenuItemBuilder::with_id("back", "Back 5 Seconds")
                .accelerator("Left")
                .build(app)?;
            let fwd_item = MenuItemBuilder::with_id("forward", "Forward 5 Seconds")
                .accelerator("Right")
                .build(app)?;
            let playback_menu = SubmenuBuilder::new(app, "Playback")
                .item(&toggle_item)
                .item(&stop_item)
                .separator()
                .item(&back_item)
                .item(&fwd_item)
                .build()?;

            let help_menu = SubmenuBuilder::new(app, "Help")
                .item(&about_item)
                .build()?;

            let mut menu_builder = MenuBuilder::new(app);
            #[cfg(target_os = "macos")]
            {
                let app_menu = SubmenuBuilder::new(app, "Pianoroll")
                    .item(&about_item)
                    .separator()
                    .item(&PredefinedMenuItem::hide(app, None)?)
                    .item(&PredefinedMenuItem::hide_others(app, None)?)
                    .item(&PredefinedMenuItem::show_all(app, None)?)
                    .separator()
                    .item(&PredefinedMenuItem::quit(app, None)?)
                    .build()?;
                menu_builder = menu_builder.item(&app_menu);
            }
            let menu = menu_builder
                .item(&file_menu)
                .item(&playback_menu)
                .item(&help_menu)
                .build()?;
            app.set_menu(menu)?;

            app.on_menu_event(|app_handle, event| {
                let id = event.id().as_ref();
                if matches!(id, "open" | "toggle" | "stop" | "back" | "forward" | "about") {
                    let _ = app_handle.emit("menu-action", id);
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_library,
            list_folder,
            load_library_song,
            load_midi_bytes,
            load_midi_path,
            open_midi_dialog,
            playback_play,
            playback_pause,
            playback_stop,
            playback_seek,
            set_tempo_scale,
            set_volume,
            set_reverb,
            set_vibrato,
            set_instrument,
            set_track_instrument,
            key_note_on,
            key_note_off,
            get_audio_stats,
            record_start,
            record_pause,
            record_resume,
            record_discard,
            record_clear,
            record_finish,
            record_save,
            take_screenshot,
            get_launch_config,
            write_verify_report,
            exit_app,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Pianoroll");
}
