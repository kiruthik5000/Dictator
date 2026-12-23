use rusty_mp3::{Error, Mp3Decoder};
use std::fs;
use std::path::Path;

const CUE_GAIN: f32 = 0.70;

fn main() {
    println!("cargo:rerun-if-changed=ui/icons/app.rc");
    println!("cargo:rerun-if-changed=ui/icons/dictation.ico");
    embed_resource::compile("ui/icons/app.rc", embed_resource::NONE)
        .manifest_required()
        .expect("Failed to embed the Windows application icon");

    println!("cargo:rerun-if-changed=audio/start.mp3");
    println!("cargo:rerun-if-changed=audio/stop.wav");
    let out = std::env::var_os("OUT_DIR").expect("Missing Cargo output directory");
    let out = Path::new(&out);
    let start = read_mp3(&fs::read("audio/start.mp3").expect("Failed to read start cue"));
    let stop = read_wav(&fs::read("audio/stop.wav").expect("Failed to read stop cue"));
    fs::write(out.join("start-cue.wav"), start.to_wav()).expect("Failed to generate start cue");
    fs::write(out.join("stop-cue.wav"), stop.to_wav()).expect("Failed to generate stop cue");
}

struct Cue {
    channels: u16,
    sample_rate: u32,
    samples: Vec<f32>,
}

impl Cue {
    // Standard 16-bit interleaved PCM keeps the embedded cues compatible with
    // Windows waveform playback, with gain applied only to the cue samples.
    fn to_wav(&self) -> Vec<u8> {
        assert!(self.channels > 0 && self.sample_rate > 0 && !self.samples.is_empty());
        assert_eq!(self.samples.len() % usize::from(self.channels), 0);
        let data_size = u32::try_from(self.samples.len() * 2).expect("Cue is too large");
        let block_align = self.channels * 2;
        let mut wav = Vec::with_capacity(44 + data_size as usize);
        wav.extend(b"RIFF");
        wav.extend((36 + data_size).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(self.channels.to_le_bytes());
        wav.extend(self.sample_rate.to_le_bytes());
        wav.extend((self.sample_rate * u32::from(block_align)).to_le_bytes());
        wav.extend(block_align.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(data_size.to_le_bytes());
        for sample in &self.samples {
            let sample = (sample.clamp(-1.0, 1.0) * CUE_GAIN * i16::MAX as f32).round() as i16;
            wav.extend(sample.to_le_bytes());
        }
        wav
    }
}

fn read_mp3(bytes: &[u8]) -> Cue {
    let mut decoder = Mp3Decoder::new();
    decoder.push(bytes);
    decoder.flush();
    let first = decoder
        .next_frame()
        .expect("Start MP3 contains no decoded audio");
    let mut cue = Cue {
        channels: first.channels,
        sample_rate: first.sample_rate,
        samples: first.samples,
    };
    loop {
        match decoder.next_frame() {
            Ok(frame) => {
                assert_eq!(frame.channels, cue.channels, "MP3 channel count changed");
                assert_eq!(
                    frame.sample_rate, cue.sample_rate,
                    "MP3 sample rate changed"
                );
                cue.samples.extend(frame.samples);
            }
            Err(Error::Eof) => break,
            Err(error) => panic!("Failed to decode start MP3: {error:?}"),
        }
    }
    cue
}

fn read_wav(bytes: &[u8]) -> Cue {
    assert!(bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE");
    let mut fmt = None;
    let mut data = None;
    let mut offset = 12;
    while offset + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let end = offset + 8 + size;
        assert!(end <= bytes.len(), "Truncated WAV chunk");
        match &bytes[offset..offset + 4] {
            b"fmt " => fmt = Some(&bytes[offset + 8..end]),
            b"data" => data = Some(&bytes[offset + 8..end]),
            _ => {}
        }
        offset = end + (size & 1);
    }
    let fmt = fmt.expect("Stop WAV has no format chunk");
    assert!(fmt.len() >= 16, "Invalid WAV format");
    let format = u16::from_le_bytes(fmt[0..2].try_into().unwrap());
    let channels = u16::from_le_bytes(fmt[2..4].try_into().unwrap());
    let sample_rate = u32::from_le_bytes(fmt[4..8].try_into().unwrap());
    let bits = u16::from_le_bytes(fmt[14..16].try_into().unwrap());
    // WAVE_FORMAT_EXTENSIBLE with the PCM subtype is also valid PCM.
    let pcm_guid = [1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113];
    assert!(
        format == 1 || (format == 0xfffe && fmt.len() >= 40 && fmt[24..40] == pcm_guid),
        "Stop WAV must use integer PCM"
    );
    assert!(
        matches!(bits, 8 | 16 | 24 | 32),
        "Unsupported PCM sample size"
    );
    let width = usize::from(bits / 8);
    let data = data.expect("Stop WAV has no data chunk");
    assert_eq!(data.len() % width, 0, "Incomplete WAV sample");
    let scale = 2.0f32.powi(i32::from(bits) - 1);
    let samples = data
        .chunks_exact(width)
        .map(|sample| {
            let value = match sample {
                [a] => i32::from(*a) - 128,
                [a, b] => i32::from(i16::from_le_bytes([*a, *b])),
                [a, b, c] => i32::from_le_bytes([*a, *b, *c, if *c & 128 != 0 { 255 } else { 0 }]),
                [a, b, c, d] => i32::from_le_bytes([*a, *b, *c, *d]),
                _ => unreachable!(),
            };
            value as f32 / scale
        })
        .collect();
    Cue {
        channels,
        sample_rate,
        samples,
    }
}
