# IZUMI_RIG

Rust-first 2.5D auto-rigging, lip-sync, and AI performance runtime for **Izumi**, **Hana**, and **Fumi** (`QUY-CHUAN-RIG-25D-CHIMERA.md` v1.4), shared by `IZUMI_TALK_RUST` (live Tauri/WebView2) and `IZUMI_STUDIO_RUST` (deterministic Remotion offline render).

## Workspace Crates

| Crate | Purpose | Coverage |
|---|---|---|
| `crates/izumi-peel-pack` | Offline Nano Banana 3 / See-Through layer packer (`alpha < 16` strip, sRGB/RGBA, `psd2live-layout` v1) | `RT-01..RT-03`, `EC-01..EC-04`, `EC-09`, `EC-13` |
| `crates/izumi-avatar-core` | 4-layer mixer (`P2L_BREATH` off, `P2L_LIP_SYNC` on), `E01..E10`, `HandPose`, Goertzel PCM lip-sync, `PerformanceDirector` | `RT-04..RT-06`, `RT-09`, `EC-05..EC-08`, `EC-12` |
| `crates/izumi-studio-adapter` | Pure-Rust `p2l-runtime` (MIT) backend & deterministic Remotion RGBA8 sequence renderer | `RT-07`, `EC-04` |
| `crates/izumi-talk-bridge` | Lock-free `rtrb` + `AtomicU32` `rodio` audio tap, `3-5 ms` Barge-In fade, 30 Hz `tauri::ipc::Channel` DTO (`40-60 ms` comp), RAM/WebGL2 guards, `ui/p2l_bridge.js` | `RT-06`, `RT-08`, `EC-10`, `EC-11` |

## Lip-sync: one viseme schema, two sources

Both sources fill the same `LipSyncFrame` (`viseme` = `A/I/U/E/O/Sil`, `mouth_open_y`, `mouth_form`, `viseme_confidence`):

| Source | Where | How |
|---|---|---|
| Offline (`IZUMI_STUDIO_RUST`, podcast) | `izumi-studio-adapter::audio_query::VisemeTimeline` | Reads mora timings (`consonant`, `consonant_length`, `vowel`, `vowel_length`, `pause_mora`) from a VOICEVOX-compatible `/audio_query`; frame-exact. Pass the result as `FrameInput::lipsync`. Call `fit_to_duration(wav_secs)` to absorb engine differences. |
| Real-time (`IZUMI_TALK_RUST`) | `izumi-avatar-core::lipsync::PcmLipSyncAnalyzer` + `vowel` | CPU-only LPC formant (F1/F2) classification of the 30 Hz PCM window, run on the 30 Hz tick (never on the audio thread). Blends over the legacy two-band estimate by confidence. Validated on synthetic vowels for F0 100-250 Hz; tune `vowel::PROTOTYPES` with real TTS output. |

**AivisSpeech (Podcast PR-01 / PR-07):** its README lists `consonant_length` / `vowel_length` as unsupported (always `0.0`), so `VisemeTimeline` refuses such a query with a clear error. For these voices the offline path runs the same LPC vowel estimator over the rendered WAV: `WavAudio::parse(bytes)` then `lipsync_frames_from_wav(&audio, fps)` (`izumi-studio-adapter::wav_lipsync`) gives one `LipSyncFrame` per video frame; or call `remotion::render_wav_sequence_sha256(backend, config, &audio, &cues)` to render straight from the WAV. `VisemeTimeline` stays available for engines that report real timings.

## License Boundaries

- **Runtime (MIT):** `p2l-runtime` (`tsunehimatoi/psd2live`) and all crates in this repository are MIT-licensed and safe to embed statically in `IZUMI_TALK_RUST` and `IZUMI_STUDIO_RUST`.
- **Not bundled:** the proprietary Live2D Cubism Core is neither used nor required; nothing in this repository links it.
- **Offline Authoring Only:** `PSD2Live Editor >= v3.9.1` (**GPL-3.0**) and `shitagaki-lab/see-through` (**Apache-2.0**) are used strictly offline to author `.p2lrt` v2 assets.

## Requirements

- Rust **1.88+** (MSRV, enforced by the `msrv` CI job; the lockfile's dependencies need it). `rust-version`, `edition`, `license` and lints are declared once in the root `Cargo.toml` (`[workspace.package]`, `[workspace.lints]`).
- Node 22+ only for the optional `ui/` bridge tests.

## Local Verification (CI Parity)

```powershell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo build --locked --release
cargo deny check
node --test crates/izumi-talk-bridge/ui/p2l_bridge.test.mjs   # Node >= 22
```

## `izumi-peel-pack` Pre-flight Billing Checklist (Google AI Pro `$10/month`)

1. Sign in to Google AI Studio with the `@gmail.com` holding Google AI Pro.
2. Claim the `$10/month` Gemini API credits.
3. Link Cloud Billing and prepay the minimum threshold (`$5`+) to unlock Paid API Key.
4. Set `GEMINI_API_KEY` in the environment before running `peel` or `hard-mask` (the key is deliberately **not** a CLI flag, so it never lands in shell history or the process list):

```powershell
$env:GEMINI_API_KEY = Read-Host "Gemini API key"
cargo run -- peel --input ./base.png --prompt "peel front hair" --out-dir ./peel_pass_01
```

## Packing layers

```powershell
# Strips alpha < 16, crops bbox, validates layout.json, orders layers by painter's rank
cargo run -- pack --name izumi_adult --input-dir ./raw_layers --out-dir ./izumi_adult_ssot
```

- Layer names are matched **exactly** (after stripping `_l/_r/_left/_right` and trailing `_<n>`) against a vocabulary, e.g. `front_hair`, `hand_l`. Unknown names produce a warning and are placed last, ungrouped.
- Extend the vocabulary with `--layer-map layers.json`: `{"tear_drop": {"rank": 77, "group": "head"}}`.
- Two input files that collapse to the same name (e.g. `front hair.png` and `front_hair.png`) are rejected.
- Packing is staged in a sibling `<out-dir>.packing` folder; on failure the previous `parts/` and `layout.json` are left untouched.

## `RT-08` Windows 11 10-Cycle RAM Budget Check

Run on Windows 11 while cycling `Izumi -> Hana -> Fumi` in `IZUMI_TALK_RUST` (verifies working-set growth from cycle 2 to peak `cycles[3..10] < 50 MB` and total system RAM `<= 15.2 GB`):

```powershell
pwsh -File scripts/measure_rt08_ram.ps1 -ProcessName izumi-talk -IncludeWebView2
```
