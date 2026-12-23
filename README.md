# Pianoroll (Rust + Tauri v2)

Pianoroll is a standalone desktop MIDI player that visualizes songs as a falling-note piano roll above an interactive 88-key keyboard with animated pedals. It is a native Rust + Tauri v2 rewrite of the Electron Pianoroll app (itself a standalone port of **PianorollV2** from [razrman/GoNetLogo](https://github.com/razrman/GoNetLogo)).

It needs no server and no network connection: the public-domain MIDI library, the GeneralUser GS SoundFont2 bank, and FFmpeg (for recording) ship inside the built app.

## Features

- **Falling-note piano roll & 88-key keyboard** (A0–C8, MIDI 21–108), color-coded by track, with clickable keys to audition notes.
- **Animated piano pedals** underneath the keyboard (Soft CC 67, Sostenuto CC 66, Sustain CC 64).
- **Native Rust SoundFont2 audio engine** (`cpal` + `rustysynth` + `midly` + GeneralUser GS v2.0.3):
  - Zero WebAudio: MIDI parsing, tempo maps, scheduling, and synthesis run natively in Rust.
  - Lock-free, allocation-free real-time audio callback driven by a sample-accurate Rust audio clock that also drives the visuals.
  - Overlapping repeated notes are trimmed at the new note's start so rapid repetitions (e.g., Joplin's *Maple Leaf Rag*) are never swallowed.
  - Sustained-instrument legato crossfade for bowed strings, winds, brass, and voice eliminates audible dips across touching or closely connected notes while keeping rests, staccato, piano, plucked, percussion, and same-pitch repeated notes crisp.
- **Full playback & expression controls**: tempo scale (0.25x–2.00x), master volume, look-ahead horizon (2–16 s), reverb & reverb level, vibrato & vibrato depth, global instrument override, per-track instrument overrides, seek bar, and keyboard shortcuts (`Space` Play/Pause, `Cmd/Ctrl+O` Open MIDI, `Left`/`Right` seek ±5 s).
- **Bundled MIDI library + Open / Drag-and-Drop**: browse bundled public-domain folders or open/drop your own `.mid`, `.midi`, or `.kar` files.
- **MP3 & MP4 Recording**: Audio (MP3) / Video (MP4) toggle, red-square Record button, whole-window capture, and Download button. Audio is tapped directly from the Rust PCM output (so silent lead-ins stay in exact A/V sync without browser AudioContext suspension drift) and muxed with FFmpeg.

## How it differs from the Electron version (1.2.1)

| Aspect | Electron (1.2.1) | Rust + Tauri v2 (2.0.0) |
| --- | --- | --- |
| Runtime | Bundled Chromium + Node.js | Native OS WebView (WKWebView on macOS, WebView2 on Windows) + Rust binary |
| Audio engine | WebAudio + FluidR3 MP3 sample zones | Native Rust `cpal` + `rustysynth` + GeneralUser GS `.sf2` (no WebAudio) |
| Audio callback | Main/renderer JS scheduler | Lock-free, allocation-free Rust real-time thread |
| Recording A/V sync | MediaRecorder + silence-gap repair | Direct Rust PCM tap + audio-clock-stamped native window snapshots |
| Bundle identifier | `com.razrman.pianoroll` | `com.razrman.pianoroll.tauri` (coexists alongside the Electron app) |

## Building from source

### Prerequisites

- **Node.js 22+** and **npm**
- **Rust** toolchain (`rustup`, Cargo, Rust 1.80+)
- Platform Tauri v2 prerequisites (Xcode Command Line Tools on macOS; Visual Studio C++ Build Tools + WebView2 on Windows)

### Commands

```bash
# Install JS dependencies
npm install

# Download GeneralUser-GS.sf2 (~31 MB) and prepare the platform FFmpeg sidecar
npm run fetch-soundfont
npm run prepare-ffmpeg

# Run JS and Rust unit tests
npm run test:all

# Run in development mode
npm run dev

# Build release app & installer (.app/.dmg on macOS, NSIS .exe on Windows)
npm run build
```

## License

Pianoroll is licensed under the **GNU General Public License, version 2 (GPL-2.0-only)** — see [LICENSE](LICENSE).
Third-party notices (GeneralUser GS SoundFont2, MIDI library, and FFmpeg GPL-3.0) are in [THIRD_PARTY.md](THIRD_PARTY.md).
