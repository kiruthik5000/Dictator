use crate::AppState;
use anyhow::{anyhow, Context, Result};
use arboard::Clipboard;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use enigo::{
    Direction::{Click, Press, Release},
    Enigo, Key, Keyboard, Settings,
};
use sherpa_onnx::{
    LinearResampler, OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig,
    VadModelConfig, VoiceActivityDetector,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const CPU_THREADS: i32 = 4;
const SAMPLE_RATE: i32 = 16_000;
const VAD_WINDOW: usize = 512;
const MAX_SPEECH_SECONDS: f32 = 15.0;
const AUDIO_QUEUE: usize = 64;
const DECODE_QUEUE: usize = 4;
type WorkerErrors = mpsc::Sender<(u64, String)>;

struct SpeechJob {
    session: u64,
    samples: Vec<f32>,
}

fn recognizer_config(
    encoder: &Path,
    decoder: &Path,
    joiner: &Path,
    tokens: &Path,
) -> OfflineRecognizerConfig {
    let mut config = OfflineRecognizerConfig::default();
    config.model_config.transducer = OfflineTransducerModelConfig {
        encoder: Some(encoder.to_string_lossy().into_owned()),
        decoder: Some(decoder.to_string_lossy().into_owned()),
        joiner: Some(joiner.to_string_lossy().into_owned()),
    };
    config.model_config.tokens = Some(tokens.to_string_lossy().into_owned());
    config.model_config.model_type = Some("nemo_transducer".into());
    config.model_config.provider = Some("cpu".into());
    config.model_config.num_threads = CPU_THREADS;
    config.decoding_method = Some("greedy_search".into());
    config
}

fn create_vad(path: &Path) -> Result<VoiceActivityDetector> {
    let mut config = VadModelConfig::default();
    config.silero_vad.model = Some(path.to_string_lossy().into_owned());
    config.silero_vad.threshold = 0.45;
    config.silero_vad.min_silence_duration = 0.85;
    config.silero_vad.min_speech_duration = 0.20;
    config.silero_vad.max_speech_duration = MAX_SPEECH_SECONDS;
    config.silero_vad.window_size = VAD_WINDOW as i32;
    config.sample_rate = SAMPLE_RATE;
    config.num_threads = 1;
    config.provider = Some("cpu".into());
    VoiceActivityDetector::create(&config, MAX_SPEECH_SECONDS + 5.0)
        .context("Failed to initialize Silero voice activity detector")
}

fn clean_transcript(raw: &str) -> String {
    let mut chars = raw.trim().chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = first.to_uppercase().collect::<String>() + chars.as_str();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

fn paste_text(text: &str, state: &AppState, session: u64) -> Result<()> {
    let mut formatted = clean_transcript(text);
    if formatted.is_empty() || !state.is_session(session) {
        return Ok(());
    }
    formatted.push(' ');
    let mut enigo =
        Enigo::new(&Settings::default()).context("Failed to initialize keyboard input")?;
    let mut clipboard = Clipboard::new().context("Failed to access clipboard")?;
    // Preserve images and other non-text clipboard contents via Unicode input.
    let Ok(previous) = clipboard.get_text() else {
        if state.is_session(session) {
            enigo.text(&formatted)?;
        }
        return Ok(());
    };
    clipboard
        .set_text(&formatted)
        .context("Failed to copy transcript to clipboard")?;
    let result = (|| -> Result<()> {
        if !state.is_session(session) {
            return Ok(());
        }
        enigo.key(Key::Control, Press)?;
        let paste = enigo.key(Key::Unicode('v'), Click);
        let release = enigo.key(Key::Control, Release);
        paste?;
        release?;
        thread::sleep(Duration::from_millis(150));
        Ok(())
    })();
    // Avoid overwriting a clipboard change made by the user during the paste.
    if clipboard.get_text().ok().as_deref() == Some(formatted.as_str()) {
        let _ = clipboard.set_text(previous);
    }
    result
}

fn input_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    state: Arc<AppState>,
    session: u64,
    tx: mpsc::SyncSender<Vec<f32>>,
    failed: Arc<AtomicBool>,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let callback_failed = Arc::clone(&failed);
    Ok(device.build_input_stream(
        config,
        move |data: &[T], _| {
            if !state.is_session(session) {
                return;
            }
            let mono: Vec<f32> = data
                .chunks_exact(channels)
                .map(|frame| {
                    frame
                        .iter()
                        .map(|sample| f32::from_sample(*sample))
                        .sum::<f32>()
                        / channels as f32
                })
                .collect();
            if mono.is_empty() {
                return;
            }
            let rms = (mono.iter().map(|s| s * s).sum::<f32>() / mono.len() as f32).sqrt();
            state.set_audio_rms((rms * 8.5).clamp(0.0, 1.0));
            if let Err(mpsc::TrySendError::Full(_)) = tx.try_send(mono) {
                callback_failed.store(true, Ordering::Release);
            }
        },
        move |error| {
            eprintln!("[AUDIO ERROR] {error}");
            failed.store(true, Ordering::Release);
        },
        None,
    )?)
}

fn open_microphone(
    state: Arc<AppState>,
    session: u64,
    tx: mpsc::SyncSender<Vec<f32>>,
    failed: Arc<AtomicBool>,
) -> Result<(cpal::Stream, i32)> {
    let device = cpal::default_host()
        .default_input_device()
        .context("No default microphone found")?;
    let supported = device
        .default_input_config()
        .context("Failed to query microphone format")?;
    let config = supported.config();
    let rate = config.sample_rate.0 as i32;
    if config.channels == 0 || rate <= 0 {
        return Err(anyhow!("Invalid microphone format"));
    }
    let stream = match supported.sample_format() {
        SampleFormat::F32 => input_stream::<f32>(&device, &config, state, session, tx, failed),
        SampleFormat::F64 => input_stream::<f64>(&device, &config, state, session, tx, failed),
        SampleFormat::I8 => input_stream::<i8>(&device, &config, state, session, tx, failed),
        SampleFormat::I16 => input_stream::<i16>(&device, &config, state, session, tx, failed),
        SampleFormat::I32 => input_stream::<i32>(&device, &config, state, session, tx, failed),
        SampleFormat::I64 => input_stream::<i64>(&device, &config, state, session, tx, failed),
        SampleFormat::U8 => input_stream::<u8>(&device, &config, state, session, tx, failed),
        SampleFormat::U16 => input_stream::<u16>(&device, &config, state, session, tx, failed),
        SampleFormat::U32 => input_stream::<u32>(&device, &config, state, session, tx, failed),
        SampleFormat::U64 => input_stream::<u64>(&device, &config, state, session, tx, failed),
        other => Err(anyhow!("Unsupported microphone format: {other:?}")),
    }
    .context("Failed to open microphone")?;
    stream.play().context("Failed to start microphone")?;
    Ok((stream, rate))
}

fn capture_session(
    state: &Arc<AppState>,
    session: u64,
    vad_path: &Path,
    jobs: &mpsc::SyncSender<SpeechJob>,
) -> Result<()> {
    let vad = create_vad(vad_path)?;
    let (tx, rx) = mpsc::sync_channel(AUDIO_QUEUE);
    let failed = Arc::new(AtomicBool::new(false));
    let (_mic, rate) = open_microphone(Arc::clone(state), session, tx, Arc::clone(&failed))?;
    let resampler = if rate == SAMPLE_RATE {
        None
    } else {
        Some(
            LinearResampler::create(rate, SAMPLE_RATE)
                .context("Failed to create microphone resampler")?,
        )
    };
    let mut buffer = Vec::with_capacity(VAD_WINDOW * 4);
    while state.is_session(session) {
        if failed.load(Ordering::Acquire) {
            return Err(anyhow!("Microphone disconnected or audio capture fell behind. Try enabling dictation again."));
        }
        let chunk = match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(samples) => samples,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(anyhow!("Microphone stream stopped"))
            }
        };
        if let Some(ref resampler) = resampler {
            buffer.extend(resampler.resample(&chunk, false));
        } else {
            buffer.extend(chunk);
        }
        let consumed = buffer.len() / VAD_WINDOW * VAD_WINDOW;
        for window in buffer[..consumed].chunks_exact(VAD_WINDOW) {
            vad.accept_waveform(window);
        }
        buffer.drain(..consumed);
        if !state.is_session(session) {
            break;
        }
        let speaking = vad.detected();
        state.recording.store(speaking, Ordering::Release);
        if speaking {
            state.mark_activity();
        }
        while let Some(segment) = vad.front() {
            vad.pop();
            if !state.is_session(session) {
                break;
            }
            if segment.samples().is_empty() {
                continue;
            }
            state.pending.fetch_add(1, Ordering::AcqRel);
            state.mark_activity();
            let job = SpeechJob {
                session,
                samples: segment.samples().to_vec(),
            };
            if jobs.try_send(job).is_err() {
                state.pending.fetch_sub(1, Ordering::AcqRel);
                return Err(anyhow!(
                    "Recognition fell behind. Try shorter dictation segments."
                ));
            }
        }
    }
    Ok(())
}

fn capture_worker(
    state: Arc<AppState>,
    vad_path: PathBuf,
    jobs: mpsc::SyncSender<SpeechJob>,
    errors: WorkerErrors,
) {
    let mut handled = 0;
    while !state.shutdown.load(Ordering::Acquire) {
        if let Some(session) = state.active_session() {
            if session != handled {
                handled = session;
                if let Err(error) = capture_session(&state, session, &vad_path, &jobs) {
                    let _ = errors.send((session, format!("{error:#}")));
                }
                state.recording.store(false, Ordering::Release);
                state.set_audio_rms(0.0);
            }
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn decode_job(recognizer: &OfflineRecognizer, job: &SpeechJob, state: &AppState) -> Result<()> {
    let stream = recognizer.create_stream();
    stream.accept_waveform(SAMPLE_RATE, &job.samples);
    recognizer.decode(&stream);
    if let Some(result) = stream.get_result() {
        paste_text(&result.text, state, job.session)?;
    }
    Ok(())
}

fn decode_worker(
    state: Arc<AppState>,
    config: OfflineRecognizerConfig,
    jobs: mpsc::Receiver<SpeechJob>,
    errors: WorkerErrors,
) {
    let mut recognizer = None;
    while !state.shutdown.load(Ordering::Acquire) {
        if state.active_session().is_none() {
            recognizer = None;
        }
        let job = match jobs.recv_timeout(Duration::from_millis(100)) {
            Ok(job) => job,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if state.is_session(job.session) {
            if recognizer.is_none() {
                recognizer = OfflineRecognizer::create(&config);
            }
            let result = match recognizer.as_ref() {
                Some(model) if state.is_session(job.session) => decode_job(model, &job, &state),
                Some(_) => Ok(()),
                None => Err(anyhow!(
                    "Failed to initialize Parakeet TDT speech recognition model"
                )),
            };
            if let Err(error) = result {
                let _ = errors.send((job.session, format!("{error:#}")));
            }
            if state.is_session(job.session) {
                state.mark_activity();
            }
        }
        state.pending.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) fn start_workers(
    state: Arc<AppState>,
    vad: PathBuf,
    encoder: PathBuf,
    decoder: PathBuf,
    joiner: PathBuf,
    tokens: PathBuf,
    errors: WorkerErrors,
) -> [JoinHandle<()>; 2] {
    let config = recognizer_config(&encoder, &decoder, &joiner, &tokens);
    let (job_tx, job_rx) = mpsc::sync_channel(DECODE_QUEUE);
    let capture_state = Arc::clone(&state);
    let capture_errors = errors.clone();
    let capture = thread::spawn(move || capture_worker(capture_state, vad, job_tx, capture_errors));
    let decode = thread::spawn(move || decode_worker(state, config, job_rx, errors));
    [capture, decode]
}

#[cfg(test)]
mod tests {
    use super::*;
    use sherpa_onnx::Wave;

    #[test]
    #[ignore = "loads the bundled 652 MB model; run explicitly for offline recognition smoke test"]
    fn bundled_audio_recognition() -> Result<()> {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"));
        let (vad_path, encoder, decoder, joiner, tokens) = crate::verify_models(base)?;
        let sample_path = encoder.parent().unwrap().join("test_wavs/0.wav");
        let wave = Wave::read(&sample_path.to_string_lossy()).context("Failed to open test WAV")?;
        assert_eq!(wave.sample_rate(), SAMPLE_RATE);
        let vad = create_vad(&vad_path)?;
        for window in wave.samples().chunks(VAD_WINDOW) {
            vad.accept_waveform(window);
        }
        vad.flush();
        let segment = vad
            .front()
            .context("VAD did not identify speech in test WAV")?;
        let config = recognizer_config(&encoder, &decoder, &joiner, &tokens);
        let recognizer =
            OfflineRecognizer::create(&config).context("Failed to load recognition model")?;
        let stream = recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE, segment.samples());
        recognizer.decode(&stream);
        let result = stream.get_result().context("No result from recognition")?;
        assert!(!result.text.trim().is_empty());
        println!("Recognized: {}", result.text);
        Ok(())
    }
}
