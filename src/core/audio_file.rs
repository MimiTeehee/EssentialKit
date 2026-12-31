//! Reads audio files: the facts the library shows, and the audio itself.

use std::{
    fs::File,
    io,
    ops::ControlFlow,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
};

use symphonia::core::{
    codecs::audio::{
        AudioCodecParameters, AudioDecoderOptions,
        well_known::{
            CODEC_ID_PCM_F32BE, CODEC_ID_PCM_F32LE, CODEC_ID_PCM_F64BE, CODEC_ID_PCM_F64LE,
        },
    },
    errors::Error as DecodeError,
    formats::{FormatOptions, FormatReader, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProbeError {
    #[error("the file could not be read: {0}")]
    Io(#[from] io::Error),
    #[error("the file is empty")]
    Empty,
    #[error("the file has no audio in it")]
    NoAudio,
    #[error("the audio is damaged or in an unknown format")]
    Damaged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioInfo {
    pub size: u64,
    /// `None` when the file does not say how long it is.
    pub duration_ms: Option<u64>,
}

pub fn probe(path: &Path) -> Result<AudioInfo, ProbeError> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    if size == 0 {
        return Err(ProbeError::Empty);
    }
    // Sample packs contain all sorts of broken files. One that trips a bug in a
    // decoder must not end the whole import.
    let duration_ms =
        catch_unwind(AssertUnwindSafe(|| duration(file, path))).unwrap_or_else(|_| {
            tracing::error!(path = %path.display(), "the audio reader panicked");
            Err(ProbeError::Damaged)
        })?;
    Ok(AudioInfo { size, duration_ms })
}

fn open(file: File, path: &Path) -> Result<Box<dyn FormatReader>, ProbeError> {
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
        hint.with_extension(extension);
    }
    let stream = MediaSourceStream::new(Box::new(file), Default::default());
    symphonia::default::get_probe()
        .probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())
        .map_err(|error| match error {
            DecodeError::IoError(error) if error.kind() != io::ErrorKind::UnexpectedEof => {
                ProbeError::Io(error)
            }
            _ => ProbeError::Damaged,
        })
}

/// What a WAV file needs to hold the audio of a file without loss.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    Int16,
    Int24,
    Float32,
}

impl Depth {
    fn of(params: &AudioCodecParameters) -> Self {
        match (params.codec, params.bits_per_sample) {
            (
                CODEC_ID_PCM_F32LE | CODEC_ID_PCM_F32BE | CODEC_ID_PCM_F64LE | CODEC_ID_PCM_F64BE,
                _,
            ) => Self::Float32,
            (_, Some(16)) => Self::Int16,
            // MP3 and Ogg don't say, and 16 bits would add noise to them.
            _ => Self::Int24,
        }
    }
}

/// How decoded audio is laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioSpec {
    pub rate: u32,
    pub channels: u16,
    pub depth: Depth,
}

/// Decodes a whole file. `take` gets interleaved audio, piece by piece, and can
/// stop early. Damaged pieces are skipped, as long as something can be decoded.
pub fn decode(
    path: &Path,
    mut take: impl FnMut(AudioSpec, &[f32]) -> ControlFlow<()>,
) -> Result<(), ProbeError> {
    let file = File::open(path)?;
    if file.metadata()?.len() == 0 {
        return Err(ProbeError::Empty);
    }
    catch_unwind(AssertUnwindSafe(|| decode_file(file, path, &mut take))).unwrap_or_else(|_| {
        tracing::error!(path = %path.display(), "the audio decoder panicked");
        Err(ProbeError::Damaged)
    })
}

fn decode_file(
    file: File,
    path: &Path,
    take: &mut dyn FnMut(AudioSpec, &[f32]) -> ControlFlow<()>,
) -> Result<(), ProbeError> {
    let mut format = open(file, path)?;
    let track = format.default_track(TrackType::Audio).ok_or(ProbeError::NoAudio)?;
    let id = track.id;
    let params = track.codec_params.as_ref().and_then(|params| params.audio());
    let params = params.ok_or(ProbeError::NoAudio)?;
    let depth = Depth::of(params);
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|_| ProbeError::Damaged)?;
    let mut first: Option<AudioSpec> = None;
    let mut samples: Vec<f32> = Vec::new();
    // An error here means that the rest can't be read. What came before can
    // still be heard.
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id != id {
            continue;
        }
        let audio = match decoder.decode(&packet) {
            Ok(audio) => audio,
            Err(DecodeError::IoError(_) | DecodeError::DecodeError(_)) => continue,
            Err(_) => break,
        };
        let spec = AudioSpec {
            rate: audio.spec().rate(),
            channels: audio.num_planes().try_into().unwrap_or(0),
            depth,
        };
        if spec.rate == 0 || spec.channels == 0 {
            return Err(ProbeError::Damaged);
        }
        // Files made of several streams can change half way. Nothing downstream
        // expects that, so they end there.
        if *first.get_or_insert(spec) != spec {
            break;
        }
        if audio.is_empty() {
            continue;
        }
        audio.copy_to_vec_interleaved(&mut samples);
        if take(spec, &samples).is_break() {
            return Ok(());
        }
    }
    if first.is_some() { Ok(()) } else { Err(ProbeError::Damaged) }
}

fn duration(file: File, path: &Path) -> Result<Option<u64>, ProbeError> {
    let mut format = open(file, path)?;
    let track = format.default_track(TrackType::Audio).ok_or(ProbeError::NoAudio)?;
    let id = track.id;
    let time_base = track.time_base;
    let rate = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .and_then(|params| params.sample_rate);
    if let (Some(frames), Some(rate)) = (track.num_frames, rate) {
        return Ok(Some(frames * 1000 / u64::from(rate.max(1))));
    }
    let Some(time_base) = time_base else { return Ok(None) };
    let millis = |ticks: u64| {
        let ticks = u128::from(ticks) * 1000 * u128::from(time_base.numer.get());
        (ticks / u128::from(time_base.denom.get())) as u64
    };
    if let Some(duration) = track.duration {
        return Ok(Some(millis(duration.get())));
    }

    // The header does not say, so add up the packets. Nothing is decoded.
    let mut ticks = 0;
    while let Ok(Some(packet)) = format.next_packet() {
        if packet.track_id == id {
            ticks += packet.dur.get();
        }
    }
    Ok((ticks > 0).then(|| millis(ticks)))
}
