//! Non-blocking audio sample audition player backed by `rodio`.
//!
//! Runs `OutputStream` on a dedicated worker thread so the GUI stays responsive
//! and rapid clicks across drum samples immediately stop the previous hit.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use rodio::{Decoder, OutputStream, Sink, Source};

enum AudioCmd {
    Play { path: PathBuf, key: String },
    Stop,
}

#[derive(Default)]
struct PlaybackState {
    playing_key: Option<String>,
    started_at: Option<Instant>,
    duration: Option<Duration>,
    last_error: Option<String>,
}

pub struct AudioPlayer {
    tx: mpsc::Sender<AudioCmd>,
    state: Arc<Mutex<PlaybackState>>,
    is_playing_flag: Arc<AtomicBool>,
}

impl AudioPlayer {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let state = Arc::new(Mutex::new(PlaybackState::default()));
        let is_playing_flag = Arc::new(AtomicBool::new(false));

        let state_bg = Arc::clone(&state);
        let flag_bg = Arc::clone(&is_playing_flag);

        thread::Builder::new()
            .name("essentialkit-audio".to_string())
            .spawn(move || {
                audio_worker_loop(rx, state_bg, flag_bg);
            })
            .ok();

        Self {
            tx,
            state,
            is_playing_flag,
        }
    }

    pub fn play(&self, key: String, path: &Path) {
        let _ = self.tx.send(AudioCmd::Play {
            path: path.to_path_buf(),
            key,
        });
    }

    pub fn stop(&self) {
        let _ = self.tx.send(AudioCmd::Stop);
    }

    pub fn playing_key(&self) -> Option<String> {
        if !self.is_playing_flag.load(Ordering::Relaxed) {
            return None;
        }
        self.state.lock().ok().and_then(|s| s.playing_key.clone())
    }

    /// Returns `(playing_key, elapsed_secs, optional_decoder_duration_secs)` while playing.
    pub fn playing_progress(&self) -> Option<(String, f32, Option<f32>)> {
        if !self.is_playing_flag.load(Ordering::Relaxed) {
            return None;
        }
        let st = self.state.lock().ok()?;
        let key = st.playing_key.clone()?;
        let elapsed = st
            .started_at
            .map(|t| t.elapsed().as_secs_f32())
            .unwrap_or(0.0);
        let dur = st.duration.map(|d| d.as_secs_f32());
        Some((key, elapsed, dur))
    }

    pub fn last_error(&self) -> Option<String> {
        self.state.lock().ok().and_then(|s| s.last_error.clone())
    }
}

fn audio_worker_loop(
    rx: mpsc::Receiver<AudioCmd>,
    state: Arc<Mutex<PlaybackState>>,
    is_playing_flag: Arc<AtomicBool>,
) {
    let Ok((_stream, stream_handle)) = OutputStream::try_default() else {
        if let Ok(mut st) = state.lock() {
            st.last_error = Some("No default audio output device available.".to_string());
        }
        return;
    };

    let mut active_sink: Option<Sink> = None;

    loop {
        // Poll periodically while playing so the play/stop icon resets when a hit finishes
        let msg = if is_playing_flag.load(Ordering::Relaxed) {
            match rx.recv_timeout(std::time::Duration::from_millis(60)) {
                Ok(cmd) => Some(cmd),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(ref sink) = active_sink
                        && sink.empty()
                    {
                        active_sink = None;
                        is_playing_flag.store(false, Ordering::Relaxed);
                        if let Ok(mut st) = state.lock() {
                            st.playing_key = None;
                            st.started_at = None;
                            st.duration = None;
                        }
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() {
                Ok(cmd) => Some(cmd),
                Err(_) => break,
            }
        };

        let Some(cmd) = msg else {
            continue;
        };

        match cmd {
            AudioCmd::Stop => {
                if let Some(sink) = active_sink.take() {
                    sink.stop();
                }
                is_playing_flag.store(false, Ordering::Relaxed);
                if let Ok(mut st) = state.lock() {
                    st.playing_key = None;
                    st.started_at = None;
                    st.duration = None;
                }
            }
            AudioCmd::Play { path, key } => {
                if let Some(sink) = active_sink.take() {
                    sink.stop();
                }

                let opened = File::open(&path)
                    .map_err(|e| format!("Could not open file: {e}"))
                    .and_then(|f| {
                        Decoder::new(BufReader::new(f))
                            .map_err(|e| format!("Could not decode audio: {e}"))
                    });

                match opened {
                    Ok(source) => {
                        let dur = source.total_duration();
                        match Sink::try_new(&stream_handle) {
                            Ok(sink) => {
                                sink.append(source);
                                sink.play();
                                active_sink = Some(sink);
                                is_playing_flag.store(true, Ordering::Relaxed);
                                if let Ok(mut st) = state.lock() {
                                    st.playing_key = Some(key);
                                    st.started_at = Some(Instant::now());
                                    st.duration = dur;
                                    st.last_error = None;
                                }
                            }
                            Err(e) => {
                                is_playing_flag.store(false, Ordering::Relaxed);
                                if let Ok(mut st) = state.lock() {
                                    st.playing_key = None;
                                    st.started_at = None;
                                    st.duration = None;
                                    st.last_error = Some(format!("Audio sink error: {e}"));
                                }
                            }
                        }
                    }
                    Err(err_msg) => {
                        is_playing_flag.store(false, Ordering::Relaxed);
                        if let Ok(mut st) = state.lock() {
                            st.playing_key = None;
                            st.started_at = None;
                            st.duration = None;
                            st.last_error = Some(err_msg);
                        }
                    }
                }
            }
        }
    }
}
