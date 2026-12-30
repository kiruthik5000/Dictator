# Dictation RS

Offline, lightweight voice dictation for Windows, built with Rust and local AI speech recognition. Speak in English and insert the transcription into your focused application using a compact animated dock.

[Installation](#installation) · [Usage](#usage) · [Workflow](#workflow) · [Project structure](#project-structure) · [Performance](#performance) · [Development](#development) · [Publishing](#publishing)

## Installation

### Requirements

- Windows 10 or 11, 64-bit.
- A working microphone.
- [Microsoft Visual C++ Redistributable (x64)](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist/). Install it if the runtime is missing.
- Approximately 650 MiB of free disk space for the default Parakeet package. Keep additional space for the downloaded ZIP.

The prebuilt application runs offline without Rust, Python, Visual Studio, or a C++ compiler.

### Download

1. Open the repository's **Releases** page and download the latest `dictation-rs-v<version>-windows-x64.zip` release asset.
2. Extract it into a permanent folder.
3. Double-click `dictation-rs.exe` to launch the recorder in the Windows system tray.

Keep this directory layout intact so the application can locate its speech models.

```text
Dictation RS/
├── dictation-rs.exe
├── silero_vad.onnx
└── sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/
    ├── encoder.int8.onnx
    ├── decoder.int8.onnx
    ├── joiner.int8.onnx
    └── tokens.txt
```

## Usage

1. Focus a text field or editor and press **Ctrl+Space** to start listening.
2. Wait for the start sound, then speak naturally. The seven dots expand into an audio-reactive waveform while you speak.
3. Pause briefly to let the app transcribe your words and insert the text automatically. The voice detector submits a segment after approximately 450 ms of silence.
4. Press the shortcut again to stop listening, or wait about eight seconds without speech for the dock to hide. A stop sound confirms the session ended. Both sounds use 70% of the original audio amplitude and play without blocking recording or changing the system volume.

If Ctrl+Space is occupied, Dictation RS tries **Ctrl+Shift+Space** and then **Ctrl+Alt+Space**. Right-click the tray icon to see the registered shortcut or select **Toggle Dock** manually.

### Launch at startup

Right-click the tray icon and enable **Run at Startup**. Windows will launch Dictation RS when you sign in. Toggle the setting again to disable it. If you move the installation folder, disable and re-enable the setting to update the startup shortcut.

## Workflow

```mermaid
flowchart TD
    S[Application startup] --> W[Load the selected recognizer and Silero in background]
    A[Global shortcut or tray toggle] --> B[Start listening session]
    B --> C[CPAL microphone capture]
    C --> D[Convert to mono, resample to 16 kHz]
    D --> E[Silero voice activity detection]
    E -->|Speech segment| F[Bounded recognition queue]
    F --> G[Parakeet ONNX or TinyASR]
    W --> G
    G --> H[Format transcription]
    H --> I[Insert text into focused application]
    C --> J[Live audio level]
    J --> K[Animated native glass dock]
    G --> K
    I --> L{Inactivity timeout}
    L -->|Continue listening| C
    L -->|Eight seconds idle| M[Close microphone and hide dock; keep model ready]
```

The microphone opens on demand. Background workers load Silero and the selected English recognizer at startup. Silero detects speech and splits it into segments of up to 15 seconds, with an approximately 450 ms silence endpoint. A separate worker recognizes queued audio while capture continues. Session checks prevent stale transcriptions from being inserted after stopping. When the app sleeps, the microphone closes and the dock stops rendering. The models remain resident until the app exits, so the next session avoids reloading them.

The lightweight UI uses a translucent Win32 layered window and tiny-skia. Listening shows gently pulsing dots, recording stretches them into a mint waveform, and transcription shows a traveling blue pulse. The focused application remains available while the overlay is displayed.

## Project structure

```text
dictation-rs/
├── src/
│   ├── main.rs                  # Win32 shell, tray, shortcut, session state
│   ├── audio.rs                 # Capture, VAD, decode queue, and text insertion
│   ├── recognizer.rs            # Model loading and segment recognition
│   └── glass.rs                 # Layered-window renderer and dot animations
├── ui/
│   ├── icons/
│   │   ├── dictation.ico        # Embedded multi-resolution Windows icon
│   │   ├── app.rc               # Windows icon resource definition
│   │   └── *.png                # Original icon artwork
│   └── overlay.slint            # Earlier UI mockup
├── audio/
│   ├── start.mp3                # Listening-ready cue
│   └── stop.wav                 # Stop-listening cue
├── glass-ui.skill/
│   └── SKILL.md                 # Glass UI implementation guide
├── sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/
│   ├── *.int8.onnx              # Local speech recognition models
│   ├── tokens.txt               # Recognition vocabulary
│   └── test_wavs/               # Offline recognition test audio
├── silero_vad.onnx              # Voice activity model
├── build.rs                    # Embed icon and prepare volume-adjusted sound cues
├── Cargo.toml                  # Rust dependencies and build settings
├── Cargo.lock                  # Pinned dependency versions
├── AGENTS.md                   # Coding agent quick reference
└── README.md                   # Project and user documentation
```

### Technology

| Component | Technology |
| --- | --- |
| Native desktop application | Rust, Win32, windows-sys |
| Microphone input | CPAL |
| Voice activity detection | Silero VAD |
| Speech recognition | NVIDIA Parakeet TDT INT8 via sherpa-onnx, or Telegram TinyASR INT4 |
| Overlay and animation | tiny-skia, GDI, layered windows |
| Global shortcut | global-hotkey |
| Text formatting and insertion | Rust, arboard, Enigo |

## Performance

Approximate results for Parakeet on a Windows laptop with a 12th-generation Intel Core i5-1235U, using the optimized release build.

| Metric | Approximate value |
| --- | ---: |
| Executable size | 20 MiB |
| Parakeet INT8 model files | 630 MiB |
| Silero VAD model | 0.6 MiB |
| Total extracted runtime files | 650 MiB |
| Idle RAM (before the background model loads) | 12–18 MiB |
| Expected idle RAM with model ready | 600–800 MiB |
| Peak recognition RAM (previous bundled WAV smoke test) | 800 MiB |
| Startup time to dock-window initialization | 3 seconds |
| Silence before segment submission | 450 ms |
| Previous cold audio processing sample | Around 8 seconds for a 7-second WAV, including model initialization |

These rounded figures combine previous local checks and an estimate for warm idle memory. Actual working set depends on the Windows version, CPU, audio length, and available memory. The model is preloaded in the background to avoid initialization between sessions, so idle RAM is higher once it is ready. Dictation immediately after opening the application may still wait for the initial warmup to complete. The earlier cold processing sample includes initialization and is not a measurement of the updated warm transcription latency.

The app uses bounded audio and speech queues, four recognition threads, and a single VAD thread. The overlay renders at approximately 30 FPS while listening and 60 FPS during active animation, with rendering suspended while hidden.

## Development

Install the Windows MSVC Rust toolchain, Visual Studio C++ build tools, and Windows SDK. Place the speech models in the repository root using the installation directory layout.

```powershell
cargo fmt --check
cargo check --locked
cargo build --release --locked
```

The build creates `target/release/dictation-rs.exe`, embeds the icon resource from `ui/icons/dictation.ico`, and converts the two files in `audio/` into embedded 16-bit PCM cues. To replace the sounds, update `audio/start.mp3` or `audio/stop.wav` and rebuild. Adjust `CUE_GAIN` in `build.rs` to change their volume. To customize the shortcut, edit the candidates in `register_hotkey()` in [src/main.rs](src/main.rs) and rebuild. See [AGENTS.md](AGENTS.md) for function-level navigation and runtime details.

### Select TinyASR

Set `ASR_BACKEND` in [src/main.rs](src/main.rs) to `AsrBackend::TinyAsr` and rebuild. Use `AsrBackend::ParakeetOnnx` for the default Parakeet model. Both modes transcribe English. The TinyASR build uses the `en` language of Telegram’s English/Russian/Ukrainian INT4 pack. [Telegram TinyASR model card](https://huggingface.co/TelegramMessenger/TinyASR)

From the repository root, use the Hugging Face CLI to download the pack and its companion VAD, then decompress them with PowerShell.

```powershell
hf download TelegramMessenger/TinyASR models/en-ru-uk.tzf.gz models/silero_vad.onnx.gz --local-dir target/tinyasr-download
if ($LASTEXITCODE -ne 0) { throw 'TinyASR download failed.' }
New-Item -ItemType Directory -Path tinyasr -Force | Out-Null
foreach ($model in 'en-ru-uk.tzf', 'silero_vad.onnx') {
    $archive = [IO.File]::OpenRead((Join-Path $PWD "target/tinyasr-download/models/$model.gz"))
    try {
        $gzip = [IO.Compression.GZipStream]::new($archive, [IO.Compression.CompressionMode]::Decompress)
        try {
            $output = [IO.File]::Create((Join-Path $PWD "tinyasr/$model.tmp"))
            try { $gzip.CopyTo($output) } finally { $output.Dispose() }
        } finally { $gzip.Dispose() }
    } finally { $archive.Dispose() }
    Move-Item -LiteralPath "tinyasr/$model.tmp" -Destination "tinyasr/$model" -Force
}
cargo build --release --locked
```

For a portable TinyASR build, put `silero_vad.onnx` beside the executable and place `en-ru-uk.tzf` and the companion `silero_vad.onnx` inside its `tinyasr/` directory. The app runs offline once those files are in place. The Rust runtime source is vendored at upstream revision `c2e03f26442ab2e4b9e14c3919a85eede2f86d84` to support offline builds. [TinyASR runtime source](https://github.com/dkaraush/tinyasr/tree/c2e03f26442ab2e4b9e14c3919a85eede2f86d84)

### Tests

```powershell
cargo test --locked --offline dots_morph_through_dictation_states
$env:DICTATOR_TEST_WAV = (Resolve-Path 'path/to/english.wav').Path
cargo test --locked --offline bundled_audio_recognition -- --ignored --nocapture
```

The first test verifies the dock's animation and alpha blending. The second recognizes a local 16 kHz mono English WAV using the selected backend. Repeat it with both source settings and the same WAV to compare transcripts and timings. If you have the Parakeet distribution, its `test_wavs/0.wav` is suitable for both settings. Run the executable in a Windows desktop session to verify microphone capture, text insertion, shortcuts, the tray, and startup behavior.

## Publishing

GitHub Releases are the recommended download location for a portable Windows package that includes the executable and model files. GitHub's regular repository file limit is 100 MiB, while the Parakeet encoder exceeds 600 MB. [GitHub large-file documentation](https://docs.github.com/en/repositories/working-with-files/managing-large-files/about-large-files-on-github).

<details>
<summary>Maintainer release steps</summary>

### 1. Push the source code

Keep generated executables and large local model files out of regular Git commits. Before staging, consider adding the following patterns to `.gitignore`.

```gitignore
/target/
/parakeet.tar.bz2
/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/
/silero_vad.onnx
/tinyasr/
/src/main.exe
/src/main.pdb
```

Configure the GitHub repository as your `origin` remote, then stage and inspect the source files.

```powershell
git add .gitignore Cargo.toml Cargo.lock build.rs README.md AGENTS.md src/ vendor/tinyasr/ ui/ audio/ glass-ui.skill/
git status
git commit -m "Prepare Dictation RS Windows release"
git push -u origin main
```

Use your actual branch name if it differs from `main`.

### 2. Prepare the portable release

```powershell
cargo build --release --locked
$version = '0.1.0'
$stage = "target\dictation-rs-v$version-windows-x64"
if (Test-Path $stage) { throw 'Choose a fresh staging folder/version.' }
New-Item -ItemType Directory -Path $stage
Copy-Item target/release/dictation-rs.exe -Destination $stage
Copy-Item silero_vad.onnx -Destination $stage
# With AsrBackend::ParakeetOnnx selected
Copy-Item sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8 -Destination $stage -Recurse
Copy-Item README.md -Destination $stage
```

For a TinyASR release, use a freshly built TinyASR executable and run the following commands in place of the Parakeet directory copy.

```powershell
New-Item -ItemType Directory -Path "$stage/tinyasr" | Out-Null
Copy-Item tinyasr/en-ru-uk.tzf,tinyasr/silero_vad.onnx -Destination "$stage/tinyasr"
Copy-Item vendor/tinyasr/LICENSE -Destination "$stage/TinyASR-LICENSE.txt"
```

Include the applicable license and attribution notices for the distributed models and linked dependencies. For Parakeet, include the packaged model README with its NVIDIA and sherpa-onnx attribution. For TinyASR, include the vendored Apache 2.0 license, the Telegram model attribution, and the MIT notice for the companion Silero VAD. [Parakeet TDT](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2) · [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) · [TinyASR model attribution](https://huggingface.co/TelegramMessenger/TinyASR#license) · [Silero VAD license](https://github.com/snakers4/silero-vad/blob/master/LICENSE)

```powershell
Compress-Archive -Path "$stage\*" -DestinationPath "$stage.zip"
Get-FileHash "$stage.zip" -Algorithm SHA256
```

Test the extracted ZIP on another Windows x64 laptop or a clean virtual machine before publishing.

### 3. Upload to GitHub Releases

1. Open **Releases** on the GitHub repository and select **Draft a new release**.
2. Choose a version tag such as `v0.1.0` and add release notes.
3. Attach `dictation-rs-v0.1.0-windows-x64.zip`. You can also attach the standalone EXE for users who already have the model files. Each release asset must be smaller than 2 GiB. [GitHub Releases documentation](https://docs.github.com/en/repositories/releasing-projects-on-github/about-releases).
4. Publish the release and share its download page. For subsequent updates, build and test a fresh ZIP with a new version tag.

</details>
