# Dictation RS

An offline, Windows-native voice dictation app written in Rust. Speak in English and insert transcribed text into the focused application using the compact animated dictation dock.

## Download and run

1. Open the repository's **Releases** page and download `dictation-rs-v0.1.0-windows-x64.zip` (or the newest version attached to a release).
2. Extract the ZIP into a permanent folder on your Windows 10 or 11 x64 computer.
3. Ensure the [Microsoft Visual C++ x64 Redistributable](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist/) is installed. The executable uses the Microsoft Visual C++ runtime.
4. Double-click `dictation-rs.exe`. It runs in the system tray. Rust and Visual Studio are unnecessary for running the prebuilt release.
5. Press **Ctrl+Space** to start listening, speak into the default microphone, and pause briefly to insert the text. The dock hides after eight seconds of inactivity.

Keep the executable and model files together inside the extracted folder. The required Parakeet model is approximately 661 MB on disk, so distributing only the executable will leave the app without speech recognition assets.

## Shortcuts and startup

Right-click the Dictation RS tray icon (check the hidden-icons arrow if needed). **Toggle Dock** shows the currently registered shortcut. The app tries Ctrl+Space, Ctrl+Shift+Space, then Ctrl+Alt+Space.

Select **Run at Startup** in the same menu to launch the app automatically when you sign in. Click again to disable it. If you move the extracted folder, disable and re-enable startup to update its shortcut.

## Build from source

Install Rust with the Windows MSVC toolchain and the Visual Studio C++ build tools including the Windows SDK. Copy the model files from the portable release into the repository root using the directory layout below.

```powershell
cargo check --locked
cargo build --release --locked
```

The executable is `target/release/dictation-rs.exe`. The build automatically embeds `ui/icons/dictation.ico` as both the Explorer and tray icon. When replacing artwork, regenerate the multi-resolution ICO and rebuild. The original artwork is in `ui/icons/`.

For changes to the default shortcuts, edit `register_hotkey` in [src/main.rs](src/main.rs) and rebuild. See [AGENTS.md](AGENTS.md) for the project map and test commands.

## Publishing a Windows release to GitHub

### 1. Push the source code

Create the repository on GitHub and configure its `origin` remote if needed. GitHub blocks individual regular Git files larger than 100 MiB, and the Parakeet encoder alone is over 600 MB. Publish the portable ZIP as a GitHub Release asset and keep the large model archive and weights outside ordinary Git commits. [GitHub large-file documentation](https://docs.github.com/en/repositories/working-with-files/managing-large-files/about-large-files-on-github).

For future commits, consider adding these local/generated paths to `.gitignore` before staging the source code:

```gitignore
/target/
/parakeet.tar.bz2
/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/
/silero_vad.onnx
/src/main.exe
/src/main.pdb
```

Stage the source, build resources and documentation explicitly. Review the staged files before committing.

```powershell
git add .gitignore Cargo.toml Cargo.lock build.rs README.md AGENTS.md src/main.rs src/audio.rs src/glass.rs ui/ glass-ui.skill/
git status
git commit -m "Prepare Dictation RS Windows release"
git push -u origin main
```

Use your actual branch name if it differs from `main`.

### 2. Prepare the portable download

Build the release and place the executable and all model assets in a fresh staging folder. Choose the version to match your release tag.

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

The package should have this minimum layout, including the model attribution and applicable license notices.

```text
dictation-rs.exe
silero_vad.onnx
README.md
sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/
  encoder.int8.onnx
  decoder.int8.onnx
  joiner.int8.onnx
  tokens.txt
  README.md
```

Include the license and attribution notices for the distributed model weights and linked dependencies. The model README includes attribution for NVIDIA Parakeet and the sherpa-onnx export. The upstream projects are [Parakeet TDT](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2), [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx), and [Silero VAD](https://github.com/snakers4/silero-vad).

Then create a ZIP containing the staging folder's contents and optionally calculate its checksum.

```powershell
Compress-Archive -Path "$stage\*" -DestinationPath "$stage.zip"
Get-FileHash "$stage.zip" -Algorithm SHA256
```

Before publishing, extract the ZIP on another Windows x64 computer (or a clean virtual machine), run the executable, and test the microphone, shortcut, transcription and tray controls.

### 3. Publish the release

1. Open your GitHub repository and go to **Releases** → **Draft a new release**.
2. Create a tag such as `v0.1.0` for the commit containing this version.
3. Give it a title and release notes.
4. Upload `dictation-rs-v0.1.0-windows-x64.zip` under the release assets. You can also attach `target/release/dictation-rs.exe` for existing users who already have the model files. GitHub permits individual release assets smaller than 2 GiB. [GitHub Releases documentation](https://docs.github.com/en/repositories/releasing-projects-on-github/about-releases).
5. Publish the release and share its download page. The attached ZIP is the runnable application package; GitHub's automatically generated source archives contain the committed source files.

For each update, build and test a fresh ZIP, use a new version tag, and publish it as a new release.
