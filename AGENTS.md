# AGENTS.md

## Quick orientation

Dictation RS is a Windows-only, offline English dictation tray application. Ctrl+Space (or **Toggle Dock** in the tray menu) starts and pauses listening. If the shortcut is occupied, the app tries Ctrl+Shift+Space and then Ctrl+Alt+Space, and displays the registered shortcut in the tray. Speech is split at silences, transcribed locally, formatted, and inserted into the focused application. The dock hides automatically after 8 seconds of inactivity.

## Code map

| File | Responsibility |
| --- | --- |
| `Cargo.toml`, `Cargo.lock` | Rust dependencies and release profile |
| `build.rs`, `ui/icons/app.rc`, `ui/icons/dictation.ico` | Windows application icon resource compiled into the EXE and loaded by the tray |
| `audio/start.mp3`, `audio/stop.wav`, `build.rs` | Cue source files, converted to embedded PCM with `CUE_GAIN` at 70% amplitude |
| `README.md` | User installation guide and instructions for preparing a GitHub release |
| `src/main.rs` | Win32 shell and message loop (`run`), shortcuts (`register_hotkey`, `set_startup_enabled`), model discovery (`resolve_base_dir`, `verify_models`), shared `AppState` |
| `src/audio.rs` | Capture VAD (`create_vad`), microphone and segmentation (`capture_session`), recognition lifecycle (`decode_worker`), text insertion (`paste_text`) |
| `src/recognizer.rs` | Backend asset checks, model loading, and segment transcription |
| `src/glass.rs` | Native tiny-skia material (`glass_material`), spring-driven capsule and animated dots (`Renderer`, `DotMotion`), GDI pixel buffer and layered-window presentation |
| `glass-ui.skill/SKILL.md` | Reusable project-specific glass UI design and implementation guidance |
| `ui/overlay.slint` | Legacy unused mockup |

## Build and verify

Run from the repository root using the Windows MSVC Rust toolchain. Keep the existing model files in place.

```powershell
cargo fmt --check
cargo check --locked --offline
cargo build --release --locked --offline
cargo test --locked --offline dots_morph_through_dictation_states
$env:DICTATOR_TEST_WAV = (Resolve-Path 'sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/test_wavs/0.wav').Path
cargo test --locked --offline bundled_audio_recognition -- --ignored --nocapture
```

Use `cargo run --locked` for development or launch `target/release/dictation-rs.exe` following a release build. The old `src/main.exe` is not a current Cargo build output. Drop `--offline` if the dependency cache is incomplete. The sherpa-onnx crate needs its matching native library; its prebuilt archive is cached under `target/sherpa-onnx-prebuilt/` when available. If startup fails, use the debug build to see console errors, check the model paths, and check that any existing startup shortcut points to the intended current executable.

The ignored smoke test opens the packaged WAV, runs VAD and the ASR model, and asserts that speech produces text. It loads the large model, so invoke it explicitly. For desktop verification, summon the dock with Ctrl+Space, speak in a text editor, verify insertion after a pause, and check that the dock disappears and the microphone closes after inactivity. Also verify the tray toggle, startup setting and Exit.

## Runtime flow and invariants

- Startup resolves the model directory from the executable or working directory and checks assets. The tray and hotkey initialize before the background workers load the neural networks. Parakeet performs a short silent warmup; no microphone is opened until listening starts. Release startup errors appear in a Windows dialog. If all shortcuts are occupied, use the tray menu.
- `AppState` uses odd/even session generations for awake/asleep. Only the active session can contribute recognized text. A new wake invalidates stale results from the previous session; pausing cancels unfinished speech as before.
- The capture worker preloads Silero, reuses it with reset detection state for each session, and opens the default input device only while awake. The embedded start cue plays after capture initialization, and the stop cue plays when the session ends. Windows plays both asynchronously without changing overall system volume. It converts interleaved input to mono `f32`, resamples to 16 kHz, and feeds 512-sample VAD windows. The VAD uses one CPU thread, about 450 ms of trailing silence, up to 15 seconds per speech segment and a 20-second internal buffer.
- The decode worker loads the recognizer selected by `ASR_BACKEND` in the background and keeps it resident until exit. Recognition uses four CPU threads. Parakeet uses greedy search and a silent warmup. TinyASR uses the English decoder and beam width four. Capture and decode have separate bounded queues (64 microphone chunks, 4 speech segments) so inference does not block microphone capture. Check the session again before text injection. Queue overload and device errors are surfaced to the user.
- `paste_text` capitalizes the first character, adds terminal punctuation and a trailing space, then handles keyboard input and restoration of the previous text clipboard. The app waits for pending recognition before auto-sleeping. Keep clipboard restoration conditional on the clipboard still containing the inserted text.
- The Win32 UI thread runs a blocking message loop. The timer is 100 ms when hidden, 33 ms for listening dots, and 16 ms during entry/exit, recording and processing. Capsule material is cached by size. Keep the layered window click-through and nonactivating to preserve the editor's focus.
- **Run at Startup** controls the existing `DictationRs.lnk` in the Windows Startup folder. Respect the user's selected setting.

## Local model assets

- `silero_vad.onnx` — voice activity detection.
- `tinyasr/en-ru-uk.tzf` and `tinyasr/silero_vad.onnx` — assets for `AsrBackend::TinyAsr` in `src/main.rs`. The root Silero file still handles capture. See the README for downloads.
- `sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/` — `encoder.int8.onnx`, `decoder.int8.onnx`, `joiner.int8.onnx`, `tokens.txt`, and a `test_wavs/0.wav` fixture. The model is English-only, about 661 MB on disk, and takes substantial memory during inference. See its README for input format and long-audio limitations.
- `parakeet.tar.bz2` — existing model archive, not required at runtime when extracted assets are present.

Keep the app offline and lightweight. Avoid loading the archive, retaining audio histories, increasing unbounded queues, or introducing a browser/UI framework for the small native dock. Model files are substantial binary assets; preserve them when editing the code.
