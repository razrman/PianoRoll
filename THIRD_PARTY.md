# Third-party material

## GoNetLogo

Pianoroll's UI layout, track color palette, MIDI playback semantics, and recording workflow are derived from
[razrman/GoNetLogo](https://github.com/razrman/GoNetLogo) (`models/gnl/PianorollV2.nlogox` and `pkg/nl/ext/midi`)
and the standalone Electron Pianoroll app. GoNetLogo is licensed under the GNU General Public License, version 2 (see `LICENSE`).

## GeneralUser GS SoundFont2

`scripts/fetch-soundfont.js` downloads **GeneralUser GS v2.0.3** (`GeneralUser-GS.sf2`, ~32 MB) by
S. Christian Collins at build time so the built desktop installer works completely offline. The SoundFont file
is not committed to this repository.

At build time, `scripts/treat-soundfont.js` (invoking `tools/soundfont/build_treated_soundfont.py`) applies
deterministic sample-loop and vibrato-smoothing treatments to GeneralUser GS v2.0.3 for smoother held notes in
Pianoroll:
- **Cello**: 3-vibrato (or 2-vibrato where smoother) seamless loops with softened loop volume swing, pitch-shifted
  high-cello zones (keys 76–99) with gentle level attenuation, and original Cello-F#2 preserved.
- **Violin, viola, oboe E4 (also used by bassoon), piccolo, double bass, and flute**: deterministic loop smoothing
  and flute reverb-dip mitigation.
- **Soprano and tenor sax** and all other instruments remain identical to the upstream GeneralUser GS v2.0.3 bank.

- Author: S. Christian Collins
- Homepage: https://schristiancollins.com/generaluser.php
- License: GeneralUser GS License v2.0 (free to use and redistribute with free or commercial software, provided the author is credited and the SoundFont is not sold by itself).

## MIDI files

`assets/midi` contains public-domain MIDI piano rolls and classical/ragtime/blues/jazz scores published in 1930
or earlier (primarily from pianorollmusic.org and the Mutopia Project, curated from GoNetLogo's MIDI library).
Non-public-domain titles noted by GoNetLogo have been excluded from this repository.

## FFmpeg (via ffmpeg-static)

`scripts/prepare-ffmpeg.js` copies a static FFmpeg binary from
[ffmpeg-static](https://github.com/eugeneware/ffmpeg-static) (package version 5.3.0) into `src-tauri/binaries/`
at build time so Tauri bundles it as a sidecar binary invoked as a separate subprocess to encode MP4 (H.264/AAC)
and MP3 recordings. The binary is not committed to this repository.

- FFmpeg: https://ffmpeg.org/
- Static binary build & release info: https://github.com/eugeneware/ffmpeg-static
- License: GNU General Public License, version 3 (GPL-3.0), per the bundled static build's configuration
  (including GPL-licensed codecs such as x264).

## Rust crates

- `tauri` / `tauri-plugin-dialog` (Apache-2.0 / MIT)
- `cpal` (Apache-2.0)
- `rustysynth` (MIT)
- `midly` (MIT)
- `crossbeam-channel` (MIT / Apache-2.0)
- `hound` (Apache-2.0)

