#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod glass;

use anyhow::{anyhow, Context, Result};
use glass::{Renderer, DOCK_TOP_Y, MARGIN, WIN_H, WIN_W};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    GetCursorPos, GetMessageW, GetSystemMetrics, KillTimer, LoadCursorW, LoadIconW, MessageBoxW,
    PostMessageW, PostQuitMessage, RegisterClassExW, SetForegroundWindow, SetTimer, ShowWindow,
    TrackPopupMenu, TranslateMessage, HICON, IDC_ARROW, IDI_APPLICATION, MB_ICONERROR, MB_OK,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, MSG, SM_CXSCREEN, SW_HIDE, SW_SHOWNOACTIVATE,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_APP, WM_COMMAND, WM_DESTROY, WM_ERASEBKGND, WM_RBUTTONUP,
    WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

// ============================================================
// CONFIGURATION (Intel i5-1235U: 2 P-cores / 4 logical threads)
// ============================================================

const IDLE_SECONDS: u64 = 8;

const MODEL_DIR_NAME: &str = "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8";
const VAD_FILE_NAME: &str = "silero_vad.onnx";

const WM_TRAYICON: u32 = WM_APP + 1;
const WM_TOGGLE_DOCK: u32 = WM_APP + 2;
const ID_TRAY_TOGGLE: usize = 1001;
const ID_TRAY_STARTUP: usize = 1002;
const ID_TRAY_EXIT: usize = 1003;
// Resource ID defined in ui/icons/app.rc.
const APP_ICON_ID: usize = 1;
static HOTKEY_LABEL: OnceLock<&'static str> = OnceLock::new();
static START_CUE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/start-cue.wav"));
static STOP_CUE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stop-cue.wav"));

// ============================================================
// WINDOWS STARTUP SHORTCUT (shell:startup — No Registry)
// ============================================================

fn startup_shortcut_path() -> Result<PathBuf> {
    let appdata = std::env::var("APPDATA").context("APPDATA environment variable not set")?;
    Ok(PathBuf::from(appdata)
        .join("Microsoft\\Windows\\Start Menu\\Programs\\Startup")
        .join("DictationRs.lnk"))
}

fn is_startup_enabled() -> bool {
    startup_shortcut_path()
        .map(|p| p.is_file())
        .unwrap_or(false)
}

fn set_startup_enabled(enable: bool) -> Result<()> {
    let shortcut = startup_shortcut_path()?;
    if !enable {
        if shortcut.is_file() {
            std::fs::remove_file(&shortcut).context("Failed to remove startup shortcut")?;
        }
        return Ok(());
    }

    let exe = std::env::current_exe().context("Failed to locate current executable")?;
    let work_dir = exe.parent().unwrap_or_else(|| Path::new("."));

    let ps_script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $s = $ws.CreateShortcut('{}'); \
         $s.TargetPath = '{}'; \
         $s.WorkingDirectory = '{}'; \
         $s.Save()",
        shortcut.display().to_string().replace('\'', "''"),
        exe.display().to_string().replace('\'', "''"),
        work_dir.display().to_string().replace('\'', "''"),
    );

    let status = Command::new("powershell")
        .args([
            "-NoProfile",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &ps_script,
        ])
        .status()
        .context("Failed to run PowerShell to create startup shortcut")?;

    if !status.success() {
        return Err(anyhow!("PowerShell shortcut creation failed: {status}"));
    }
    Ok(())
}

// ============================================================
// SPRING PHYSICS (Apple-style interruptible motion)
// ============================================================

#[derive(Clone, Copy)]
struct Spring {
    value: f32,
    velocity: f32,
    target: f32,
    stiffness: f32,
    damping: f32,
}

impl Spring {
    fn new(v: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            value: v,
            velocity: 0.0,
            target: v,
            stiffness,
            damping,
        }
    }

    fn update(&mut self, dt: f32) {
        let steps = ((dt / 0.004).ceil() as i32).max(1);
        let h = dt / steps as f32;
        for _ in 0..steps {
            let force = -self.stiffness * (self.value - self.target) - self.damping * self.velocity;
            self.velocity += force * h;
            self.value += self.velocity * h;
        }
    }

    fn settled(&self) -> bool {
        (self.value - self.target).abs() < 0.002 && self.velocity.abs() < 0.002
    }
}

// ============================================================
// SINGLE-INSTANCE GUARD
// ============================================================

struct InstanceLock(HANDLE);

impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn acquire_single_instance_lock() -> Result<Option<InstanceLock>> {
    let name: Vec<u16> = "Local\\DictationRs".encode_utf16().chain(Some(0)).collect();
    unsafe {
        let handle = CreateMutexW(null(), 0, name.as_ptr());
        if handle.is_null() {
            return Err(std::io::Error::last_os_error())
                .context("Failed to acquire single-instance lock");
        }
        let existed = GetLastError() == ERROR_ALREADY_EXISTS;
        let lock = InstanceLock(handle);
        Ok((!existed).then_some(lock))
    }
}

// ============================================================
// SHARED APPLICATION STATE
// ============================================================

struct AppState {
    // Odd generations are awake; even generations are asleep. Results from an
    // earlier recording session cannot be pasted into a later one.
    session: AtomicU64,
    recording: AtomicBool,
    pending: AtomicU32,
    shutdown: AtomicBool,
    started: Instant,
    last_activity_ms: AtomicU64,
    audio_rms_bits: AtomicU32,
    cue_lock: Mutex<()>,
}

impl AppState {
    fn new() -> Self {
        Self {
            session: AtomicU64::new(0),
            recording: AtomicBool::new(false),
            pending: AtomicU32::new(0),
            shutdown: AtomicBool::new(false),
            started: Instant::now(),
            last_activity_ms: AtomicU64::new(0),
            audio_rms_bits: AtomicU32::new(0.0f32.to_bits()),
            cue_lock: Mutex::new(()),
        }
    }

    fn active_session(&self) -> Option<u64> {
        let session = self.session.load(Ordering::Acquire);
        (session % 2 == 1 && !self.shutdown.load(Ordering::Acquire)).then_some(session)
    }

    fn is_session(&self, session: u64) -> bool {
        self.active_session() == Some(session)
    }

    fn set_audio_rms(&self, rms: f32) {
        self.audio_rms_bits.store(rms.to_bits(), Ordering::Relaxed);
    }

    fn get_audio_rms(&self) -> f32 {
        f32::from_bits(self.audio_rms_bits.load(Ordering::Relaxed))
    }

    fn mark_activity(&self) {
        self.last_activity_ms
            .store(self.started.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    fn idle_seconds(&self) -> u64 {
        let now = self.started.elapsed().as_millis() as u64;
        now.saturating_sub(self.last_activity_ms.load(Ordering::Relaxed)) / 1000
    }

    fn wake(&self) {
        if self.active_session().is_some() {
            return;
        }
        self.set_audio_rms(0.0);
        self.mark_activity();
        self.session.fetch_add(1, Ordering::AcqRel);
    }

    fn play_start_cue(&self, session: u64) {
        let _cue = self.cue_lock.lock().unwrap();
        if self.is_session(session) {
            play_cue(START_CUE);
        }
    }

    fn sleep(&self) {
        // Serialize with the capture-ready cue so a previous session cannot
        // play its start sound after the stop cue.
        let _cue = self.cue_lock.lock().unwrap();
        if self.active_session().is_none() {
            return;
        }
        self.session.fetch_add(1, Ordering::AcqRel);
        self.recording.store(false, Ordering::Release);
        self.set_audio_rms(0.0);
        play_cue(STOP_CUE);
    }

    fn toggle(&self) {
        if self.active_session().is_some() {
            self.sleep();
        } else {
            self.wake();
        }
    }
}

// ============================================================
// SYSTEM TRAY ICON
// ============================================================

struct TrayIcon {
    hwnd: HWND,
}

unsafe fn load_app_icon() -> HICON {
    let icon = LoadIconW(GetModuleHandleW(null()), APP_ICON_ID as *const u16);
    if icon.is_null() {
        LoadIconW(null_mut(), IDI_APPLICATION)
    } else {
        icon
    }
}

impl TrayIcon {
    unsafe fn new(hwnd: HWND) -> Result<Self> {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAYICON;
        nid.hIcon = load_app_icon();

        let tip = match HOTKEY_LABEL.get() {
            Some(label) => format!("Dictation RS ({label})"),
            None => "Dictation RS".to_string(),
        };
        let tip: Vec<u16> = tip.encode_utf16().chain(Some(0)).collect();
        let len = tip.len().min(nid.szTip.len());
        nid.szTip[..len].copy_from_slice(&tip[..len]);

        if Shell_NotifyIconW(NIM_ADD, &nid) == 0 {
            return Err(anyhow!("Failed to create system tray icon"));
        }
        Ok(Self { hwnd })
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = self.hwnd;
            nid.uID = 1;
            Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }
}

unsafe fn show_tray_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }

    let toggle_label = match HOTKEY_LABEL.get() {
        Some(label) => format!("Toggle Dock ({label})"),
        None => "Toggle Dock".to_string(),
    };
    let toggle_label: Vec<u16> = toggle_label.encode_utf16().chain(Some(0)).collect();
    let startup_label: Vec<u16> = "Run at Startup\0".encode_utf16().collect();
    let exit_label: Vec<u16> = "Exit\0".encode_utf16().collect();

    let startup_flags = if is_startup_enabled() {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING
    };

    AppendMenuW(menu, MF_STRING, ID_TRAY_TOGGLE, toggle_label.as_ptr());
    AppendMenuW(menu, startup_flags, ID_TRAY_STARTUP, startup_label.as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    AppendMenuW(menu, MF_STRING, ID_TRAY_EXIT, exit_label.as_ptr());

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    TrackPopupMenu(
        menu,
        TPM_BOTTOMALIGN | TPM_LEFTALIGN,
        pt.x,
        pt.y,
        0,
        hwnd,
        null(),
    );
    DestroyMenu(menu);
}

unsafe extern "system" fn dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_TRAYICON => {
            if lparam as u32 == WM_RBUTTONUP {
                show_tray_menu(hwnd);
            }
            0
        }
        WM_COMMAND => {
            match wparam & 0xFFFF {
                ID_TRAY_TOGGLE => {
                    PostMessageW(hwnd, WM_TOGGLE_DOCK, 0, 0);
                }
                ID_TRAY_STARTUP => {
                    let next = !is_startup_enabled();
                    if let Err(err) = set_startup_enabled(next) {
                        eprintln!("[STARTUP ERROR] {err:#}");
                    } else {
                        println!("[STARTUP] Run at startup: {next}");
                    }
                }
                ID_TRAY_EXIT => PostQuitMessage(0),
                _ => {}
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn create_dock_window() -> Result<HWND> {
    let hinstance = GetModuleHandleW(null());
    let class_name: Vec<u16> = "DictationGlassDockClass\0".encode_utf16().collect();

    let icon = load_app_icon();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(dock_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: icon,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: icon,
    };

    if RegisterClassExW(&wc) == 0 {
        return Err(anyhow!("RegisterClassExW failed"));
    }

    let screen_w = GetSystemMetrics(SM_CXSCREEN);
    let x = (screen_w - WIN_W) / 2;
    let y = -WIN_H; // starts fully above the screen; springs down on wake

    // LAYERED  -> per-pixel alpha via UpdateLayeredWindow (smooth edges, real transparency)
    // TRANSPARENT -> mouse clicks fall through to whatever is under the pill
    let ex_style =
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
    let hwnd = CreateWindowExW(
        ex_style,
        class_name.as_ptr(),
        class_name.as_ptr(),
        WS_POPUP,
        x,
        y,
        WIN_W,
        WIN_H,
        null_mut(),
        null_mut(),
        hinstance,
        null(),
    );

    if hwnd.is_null() {
        return Err(anyhow!("CreateWindowExW failed"));
    }

    Ok(hwnd)
}

fn play_cue(wav: &'static [u8]) {
    // Embedded PCM is valid for the entire process lifetime. Asynchronous
    // playback leaves microphone capture and the UI free to continue.
    unsafe {
        PlaySoundW(
            wav.as_ptr().cast(),
            null_mut(),
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

// ============================================================
// MODEL PATH DISCOVERY & INITIALIZATION
// ============================================================

fn resolve_base_dir() -> PathBuf {
    let starts = [
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf)),
        std::env::current_dir().ok(),
    ];

    for start in starts.into_iter().flatten() {
        for ancestor in start.ancestors() {
            if ancestor.join(VAD_FILE_NAME).is_file() {
                return ancestor.to_path_buf();
            }
        }
    }

    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn verify_models(base: &Path) -> Result<(PathBuf, PathBuf, PathBuf, PathBuf, PathBuf)> {
    let vad = base.join(VAD_FILE_NAME);
    let model_dir = base.join(MODEL_DIR_NAME);
    let encoder = model_dir.join("encoder.int8.onnx");
    let decoder = model_dir.join("decoder.int8.onnx");
    let joiner = model_dir.join("joiner.int8.onnx");
    let tokens = model_dir.join("tokens.txt");

    for path in [&vad, &encoder, &decoder, &joiner, &tokens] {
        if !path.is_file() {
            return Err(anyhow!("Missing required model file: {}", path.display()));
        }
    }
    Ok((vad, encoder, decoder, joiner, tokens))
}

fn show_error(error: &str) {
    eprintln!("{error}");
    let message: Vec<u16> = error.encode_utf16().chain(Some(0)).collect();
    let title: Vec<u16> = "Dictation RS".encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(
            null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn register_hotkey() -> Result<(GlobalHotKeyManager, HotKey, &'static str)> {
    let manager = GlobalHotKeyManager::new().context("Failed to initialize global hotkeys")?;
    let candidates = [
        (Modifiers::CONTROL, "Ctrl+Space"),
        (Modifiers::CONTROL | Modifiers::SHIFT, "Ctrl+Shift+Space"),
        (Modifiers::CONTROL | Modifiers::ALT, "Ctrl+Alt+Space"),
    ];
    for (modifiers, label) in candidates {
        let hotkey = HotKey::new(Some(modifiers), Code::Space);
        if manager.register(hotkey).is_ok() {
            return Ok((manager, hotkey, label));
        }
    }
    Err(anyhow!("All dictation shortcuts are occupied"))
}

fn run() -> Result<()> {
    let Some(_instance_lock) = acquire_single_instance_lock()? else {
        return Ok(());
    };
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let base = resolve_base_dir();
    let (vad_path, enc_path, dec_path, join_path, tok_path) = verify_models(&base)?;
    let hwnd = unsafe { create_dock_window()? };
    let (_hotkey_manager, toggle_hotkey, hotkey_error) = match register_hotkey() {
        Ok((manager, hotkey, label)) => {
            let _ = HOTKEY_LABEL.set(label);
            (Some(manager), Some(hotkey), None)
        }
        Err(error) => (None, None, Some(error)),
    };
    let _tray_icon = unsafe { TrayIcon::new(hwnd)? };
    let mut renderer = Renderer::new()?;
    if let Some(error) = hotkey_error {
        show_error(&format!("{error}. Use Toggle Dock in the tray menu."));
    }
    let state = Arc::new(AppState::new());
    let (error_tx, error_rx) = mpsc::channel();
    let workers = audio::start_workers(
        Arc::clone(&state),
        vad_path,
        enc_path,
        dec_path,
        join_path,
        tok_path,
        error_tx,
    );

    const TIMER_ID: usize = 1;
    const IDLE_TIMER_MS: u32 = 100;
    const LISTENING_TIMER_MS: u32 = 33;
    const ACTIVE_TIMER_MS: u32 = 16;
    if unsafe { SetTimer(hwnd, TIMER_ID, IDLE_TIMER_MS, None) } == 0 {
        state.shutdown.store(true, Ordering::Release);
        return Err(anyhow!("Failed to initialize dock timer"));
    }
    let hotkey_rx = GlobalHotKeyEvent::receiver();
    let start_time = Instant::now();
    let mut last_frame = Instant::now();
    let mut last_toggle = Instant::now() - Duration::from_secs(1);
    let mut was_visible = false;
    let mut smooth_amp = 0.0f32;
    let mut slide_spring = Spring::new(0.0, 210.0, 24.0);
    let mut timer_interval = IDLE_TIMER_MS;
    let docked_y = DOCK_TOP_Y - MARGIN;
    let hidden_y = -WIN_H - 4;

    let result = (|| -> Result<()> {
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            loop {
                let status = GetMessageW(&mut msg, null_mut(), 0, 0);
                if status == -1 {
                    return Err(anyhow!("Windows message loop failed"));
                }
                if status == 0 {
                    break;
                }
                if msg.hwnd == hwnd && msg.message == WM_TOGGLE_DOCK {
                    state.toggle();
                }
                if msg.hwnd == hwnd && msg.message == WM_TIMER && msg.wParam == TIMER_ID {
                    while let Ok(event) = hotkey_rx.try_recv() {
                        if toggle_hotkey.is_some_and(|hotkey| event.id == hotkey.id())
                            && event.state == HotKeyState::Released
                            && last_toggle.elapsed() >= Duration::from_millis(200)
                        {
                            last_toggle = Instant::now();
                            state.toggle();
                        }
                    }
                    while let Ok(error) = error_rx.try_recv() {
                        match error {
                            audio::WorkerError::Startup(message) => {
                                state.sleep();
                                show_error(&message);
                            }
                            audio::WorkerError::Session(session, message)
                                if state.is_session(session) =>
                            {
                                state.sleep();
                                show_error(&message);
                            }
                            audio::WorkerError::Session(_, _) => {}
                        }
                    }
                    let speaking = state.recording.load(Ordering::Acquire);
                    let processing = state.pending.load(Ordering::Acquire) > 0;
                    if state.active_session().is_some()
                        && !speaking
                        && !processing
                        && state.idle_seconds() >= IDLE_SECONDS
                    {
                        state.sleep();
                    }
                    let awake = state.active_session().is_some();
                    let now = Instant::now();
                    let dt = (now - last_frame).as_secs_f32().clamp(0.001, 0.05);
                    last_frame = now;
                    slide_spring.target = if awake { 1.0 } else { 0.0 };
                    slide_spring.update(dt);
                    let visible = awake || !slide_spring.settled();
                    let interval = if !visible {
                        IDLE_TIMER_MS
                    } else if !slide_spring.settled() || speaking || processing {
                        ACTIVE_TIMER_MS
                    } else {
                        LISTENING_TIMER_MS
                    };
                    if interval != timer_interval {
                        timer_interval = interval;
                        SetTimer(hwnd, TIMER_ID, interval, None);
                    }
                    if visible {
                        let x = (GetSystemMetrics(SM_CXSCREEN) - WIN_W) / 2;
                        let y = (hidden_y as f32
                            + (docked_y - hidden_y) as f32 * slide_spring.value.clamp(0.0, 1.0))
                        .round() as i32;
                        let live = awake && speaking;
                        let busy = awake && processing;
                        let target = if live {
                            state.get_audio_rms().max(0.12)
                        } else {
                            0.0
                        };
                        let response = if target > smooth_amp { 20.0 } else { 10.0 };
                        smooth_amp += (target - smooth_amp) * (1.0 - (-dt * response).exp());
                        renderer.draw(
                            start_time.elapsed().as_secs_f32(),
                            dt,
                            live,
                            busy,
                            smooth_amp,
                        );
                        if let Err(error) = renderer.present(hwnd, x, y) {
                            eprintln!("[OVERLAY ERROR] {error:#}");
                            continue;
                        }
                        if !was_visible {
                            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        }
                    } else if was_visible {
                        ShowWindow(hwnd, SW_HIDE);
                        smooth_amp = 0.0;
                        renderer.reset();
                    }
                    was_visible = visible;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            KillTimer(hwnd, TIMER_ID);
        }
        Ok(())
    })();
    state.shutdown.store(true, Ordering::Release);
    // Capture exits promptly. Decode may finish its current native call, but
    // checks the session again before injecting text.
    for worker in workers {
        let _ = worker.join();
    }
    result
}

fn main() {
    if let Err(error) = run() {
        show_error(&format!("{error:#}"));
    }
}
