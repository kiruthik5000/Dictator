use anyhow::{anyhow, Context, Result};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineTransducerModelConfig};
use std::path::{Path, PathBuf};

const CPU_THREADS: usize = 4;
const TINYASR_LANGUAGE: &str = "en";

// The application chooses one of these at compile time.
#[allow(dead_code)]
#[derive(Clone, Copy)]
pub(super) enum AsrBackend {
    ParakeetOnnx,
    TinyAsr,
}

pub(super) enum RecognizerPaths {
    ParakeetOnnx {
        encoder: PathBuf,
        decoder: PathBuf,
        joiner: PathBuf,
        tokens: PathBuf,
    },
    TinyAsr {
        model: PathBuf,
        vad: PathBuf,
    },
}

impl RecognizerPaths {
    pub(super) fn verify(base: &Path, backend: AsrBackend) -> Result<Self> {
        let paths = match backend {
            AsrBackend::ParakeetOnnx => {
                let dir = base.join("sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8");
                Self::ParakeetOnnx {
                    encoder: dir.join("encoder.int8.onnx"),
                    decoder: dir.join("decoder.int8.onnx"),
                    joiner: dir.join("joiner.int8.onnx"),
                    tokens: dir.join("tokens.txt"),
                }
            }
            AsrBackend::TinyAsr => {
                let dir = base.join("tinyasr");
                Self::TinyAsr {
                    model: dir.join("en-ru-uk.tzf"),
                    vad: dir.join("silero_vad.onnx"),
                }
            }
        };
        let required: &[&Path] = match &paths {
            Self::ParakeetOnnx {
                encoder,
                decoder,
                joiner,
                tokens,
            } => &[encoder, decoder, joiner, tokens],
            Self::TinyAsr { model, vad } => &[model, vad],
        };
        for path in required {
            verify_model_file(path)?;
        }
        Ok(paths)
    }
}

pub(super) fn verify_model_file(path: &Path) -> Result<()> {
    if !path.is_file() {
        return Err(anyhow!("Missing required model file: {}", path.display()));
    }
    Ok(())
}

pub(super) enum Recognizer {
    ParakeetOnnx(OfflineRecognizer),
    TinyAsr(Box<tinyasr::Models>),
}

impl Recognizer {
    pub(super) fn load(paths: &RecognizerPaths) -> Result<Self> {
        let recognizer = match paths {
            RecognizerPaths::ParakeetOnnx {
                encoder,
                decoder,
                joiner,
                tokens,
            } => {
                let mut config = OfflineRecognizerConfig::default();
                config.model_config.transducer = OfflineTransducerModelConfig {
                    encoder: Some(encoder.to_string_lossy().into_owned()),
                    decoder: Some(decoder.to_string_lossy().into_owned()),
                    joiner: Some(joiner.to_string_lossy().into_owned()),
                };
                config.model_config.tokens = Some(tokens.to_string_lossy().into_owned());
                config.model_config.model_type = Some("nemo_transducer".into());
                config.model_config.provider = Some("cpu".into());
                config.model_config.num_threads = CPU_THREADS as i32;
                config.decoding_method = Some("greedy_search".into());
                Self::ParakeetOnnx(
                    OfflineRecognizer::create(&config)
                        .context("Failed to initialize Parakeet TDT speech recognition model")?,
                )
            }
            RecognizerPaths::TinyAsr { model, vad } => {
                let mut models = tinyasr::Models::load_file(model, vad)
                    .map_err(|error| anyhow!("{error}"))
                    .with_context(|| {
                        format!(
                            "Failed to load TinyASR models ({}, {})",
                            model.display(),
                            vad.display()
                        )
                    })?;
                models.set_threads(CPU_THREADS);
                Self::TinyAsr(Box::new(models))
            }
        };
        // Warm Parakeet's inference path and validate TinyASR's English
        // decoder setup. TinyASR may skip inference on silent input.
        recognizer.transcribe(&[0.0; crate::audio::SAMPLE_RATE as usize])?;
        Ok(recognizer)
    }

    pub(super) fn transcribe(&self, samples: &[f32]) -> Result<String> {
        match self {
            Self::ParakeetOnnx(recognizer) => {
                let stream = recognizer.create_stream();
                stream.accept_waveform(crate::audio::SAMPLE_RATE, samples);
                recognizer.decode(&stream);
                Ok(stream
                    .get_result()
                    .map_or_else(String::new, |result| result.text))
            }
            Self::TinyAsr(models) => {
                let mut transcription =
                    tinyasr::Transcription::new(models, TINYASR_LANGUAGE, tinyasr::DEFAULT_BEAM)
                        .map_err(|error| {
                            anyhow!("Failed to initialize TinyASR English transcription: {error}")
                        })?;
                transcription.push(samples);
                transcription.finish();
                let mut transcript = String::new();
                for word in transcription.flatten() {
                    if !transcript.is_empty() && !word.join {
                        transcript.push(' ');
                    }
                    transcript.push_str(&word.text);
                }
                Ok(transcript)
            }
        }
    }
}
