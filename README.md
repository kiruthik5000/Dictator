# Dictation RS

Offline, lightweight voice dictation for Windows, built with Rust and local AI speech recognition. Speak in English and insert the transcription into your focused application using a compact animated dock.

[Installation](#installation) · [Usage](#usage) · [Workflow](#workflow) · [Project structure](#project-structure) · [Performance](#performance) · [Development](#development) · [Publishing](#publishing)

## Installation

### Requirements

- Windows 10 or 11, 64-bit.
- A working microphone.
- [Microsoft Visual C++ Redistributable (x64)](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist/). Install it if the runtime is missing.
- Approximately 650 MiB of free disk space for the extracted executable and speech models. Keep additional space for the downloaded ZIP.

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
2. Speak naturally. The seven dots expand into an audio-reactive waveform while you speak.
3. Pause briefly to let the app transcribe your words and insert the text automatically.
4. Press the shortcut again to stop listening, or wait about eight seconds without speech for the dock to hide.

If Ctrl+Space is occupied, Dictation RS tries **Ctrl+Shift+Space** and then **Ctrl+Alt+Space**. Right-click the tray icon to see the registered shortcut or select **Toggle Dock** manually.

### Launch at startup

Right-click the tray icon and enable **Run at Startup**. Windows will launch Dictation RS when you sign in. Toggle the setting again to disable it. If you move the installation folder, disable and re-enable the setting to update the startup shortcut.

## Workflow

```mermaid
flowchart TD
    A[Global shortcut or tray toggle] --> B[Start listening session]
    B --> C[CPAL microphone capture]
    C --> D[Convert to mono, resample to 16 kHz]
    D --> E[Silero voice activity detection]
    E -->|Speech segment| F[Bounded recognition queue]
    F --> G[Parakeet TDT INT8 via sherpa-onnx]
    G --> H[Format transcription]
    H --> I[Insert text into focused application]
    C --> J[Live audio level]
    J --> K[Animated native glass dock]
    G --> K
    I --> L{Inactivity timeout}
    L -->|Continue listening| C
    L -->|Eight seconds idle| M[Close microphone, release model, hide dock]
```

The microphone opens on demand. Silero detects speech and splits it into segments of up to 15 seconds. A separate worker loads the Parakeet model when the first speech segment arrives and recognizes queued audio while capture continues. Session checks prevent stale transcriptions from being inserted after stopping. When the app sleeps, the microphone closes, the recognizer is released, and the dock stops rendering.

The lightweight UI uses a translucent Win32 layered window and tiny-skia. Listening shows gently pulsing dots, recording stretches them into a mint waveform, and transcription shows a traveling blue pulse. The focused application remains available while the overlay is displayed.

## Project structure

```text
dictation-rs/
├── src/
│   ├── main.rs                  # Win32 shell, tray, shortcut, session state
│   ├── audio.rs                 # Capture, VAD, ASR, text formatting and insertion
│   └── glass.rs                 # Layered-window renderer and dot animations
├── ui/
│   ├── icons/
│   │   ├── dictation.ico        # Embedded multi-resolution Windows icon
│   │   ├── app.rc               # Windows icon resource definition
│   │   └── *.png                # Original icon artwork
│   └── overlay.slint            # Earlier UI mockup
├── glass-ui.skill/
│   └── SKILL.md                 # Glass UI implementation guide
├── sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/
│   ├── *.int8.onnx              # Local speech recognition models
│   ├── tokens.txt               # Recognition vocabulary
│   └── test_wavs/               # Offline recognition test audio
├── silero_vad.onnx              # Voice activity model
├── build.rs                    # Embed Windows icon resources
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
| Speech recognition | NVIDIA Parakeet TDT INT8, sherpa-onnx |
| Overlay and animation | tiny-skia, GDI, layered windows |
| Global shortcut | global-hotkey |
| Text formatting and insertion | Rust, arboard, Enigo |

## Performance

Approximate results observed on a Windows laptop with a 12th-generation Intel Core i5-1235U, using the optimized release build.

| Metric | Approximate value |
| --- | ---: |
| Executable size | 20 MiB |
| Parakeet INT8 model files | 630 MiB |
| Silero VAD model | 0.6 MiB |
| Total extracted runtime files | 650 MiB |
| Idle RAM (fresh startup, tray only) | 12–18 MiB |
| Peak recognition RAM (bundled WAV smoke test) | 800 MiB |
| Startup time to dock-window initialization | 3 seconds |
| Audio processing sample | Around 8 seconds for a 7-second WAV, including model initialization |

These rounded figures are indicative of previous local checks and depend on the Windows version, CPU, audio length, model-loading state, and available memory. The recognition figure is the approximate peak working set of the offline model smoke test, so live dictation may consume more or less memory. The model stays loaded during an active session after the first speech segment arrives and is released when the recorder sleeps. The first transcription may take longer because of model loading.

The app uses bounded audio and speech queues, four recognition threads, and a single VAD thread. The overlay renders at approximately 30 FPS while listening and 60 FPS during active animation, with rendering suspended while hidden.

## Development

Install the Windows MSVC Rust toolchain, Visual Studio C++ build tools, and Windows SDK. Place the speech models in the repository root using the installation directory layout.

```powershell
cargo fmt --check
cargo check --locked
cargo build --release --locked
```

The build creates `target/release/dictation-rs.exe` and embeds the icon resource from `ui/icons/dictation.ico`. To customize the shortcut, edit the candidates in `register_hotkey()` in [src/main.rs](src/main.rs) and rebuild. See [AGENTS.md](AGENTS.md) for function-level navigation and runtime details.

### Tests

```powershell
cargo test --locked --offline dots_morph_through_dictation_states
cargo test --locked --offline bundled_audio_recognition -- --ignored --nocapture
```

The first test verifies the dock's animation and alpha blending. The second loads the bundled speech model and recognizes a local WAV file. Run the executable in a Windows desktop session to verify microphone capture, text insertion, shortcuts, the tray, and startup behavior.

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
/src/main.exe
/src/main.pdb
```

Configure the GitHub repository as your `origin` remote, then stage and inspect the source files.

```powershell
git add .gitignore Cargo.toml Cargo.lock build.rs README.md AGENTS.md src/main.rs src/audio.rs src/glass.rs ui/ glass-ui.skill/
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
Copy-Item sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8 -Destination $stage -Recurse
Copy-Item README.md -Destination $stage
```

Include the applicable license and attribution notices for the distributed models and linked dependencies. The packaged model README includes attribution for NVIDIA Parakeet and the sherpa-onnx export. Upstream projects include [Parakeet TDT](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2), [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx), and [Silero VAD](https://github.com/snakers4/silero-vad).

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
