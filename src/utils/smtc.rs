//! Windows System Media Transport Controls (SMTC) integration via WinRT
//! (`ISystemMediaTransportControlsInterop::GetForWindow`).
//!
//! Feeds live title, subtitle, mode, and play/pause status to Windows' native media
//! flyout, hardware media keys, and YASB Media widget, while forwarding Play/Pause/
//! Next/Previous/Stop commands back into EssentialKit's audio playback state.

#[cfg(not(windows))]
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmtcCommand {
    Play,
    Pause,
    Next,
    Previous,
    Stop,
}

#[cfg(windows)]
mod win_smtc {
    use std::{
        ffi::c_void,
        path::{Path, PathBuf},
        sync::{Arc, Mutex},
    };

    use windows::{
        Foundation::TypedEventHandler,
        Media::{
            MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
            SystemMediaTransportControlsButton, SystemMediaTransportControlsButtonPressedEventArgs,
        },
        Win32::{
            Foundation::HWND,
            System::WinRT::ISystemMediaTransportControlsInterop,
        },
        core::{HSTRING, Result, factory},
    };

    use super::SmtcCommand;

    pub struct SmtcController {
        controls: Option<SystemMediaTransportControls>,
        initialized: bool,
        last_key: Option<(Option<PathBuf>, String, String, String)>,
        last_playing: Option<(bool, bool)>,
        pending: Arc<Mutex<Vec<SmtcCommand>>>,
    }

    impl Default for SmtcController {
        fn default() -> Self {
            Self::new()
        }
    }

    impl SmtcController {
        pub fn new() -> Self {
            Self {
                controls: None,
                initialized: false,
                last_key: None,
                last_playing: None,
                pending: Arc::new(Mutex::new(Vec::new())),
            }
        }

        /// Lazily initializes SMTC on `hwnd_raw`. Safe to call multiple times; never panics.
        pub fn init(
            &mut self,
            hwnd_raw: isize,
            wake_cb: impl Fn(SmtcCommand) + Send + Sync + 'static,
        ) {
            if self.initialized || hwnd_raw == 0 {
                return;
            }
            self.initialized = true;

            let init_res = (|| -> Result<SystemMediaTransportControls> {
                let interop: ISystemMediaTransportControlsInterop =
                    factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
                // SAFETY: `hwnd_raw` is the live Win32 main window handle owned by eframe.
                let smtc: SystemMediaTransportControls =
                    unsafe { interop.GetForWindow(HWND(hwnd_raw as *mut c_void))? };
                smtc.SetIsEnabled(true)?;
                smtc.SetIsPlayEnabled(true)?;
                smtc.SetIsPauseEnabled(true)?;
                smtc.SetIsNextEnabled(true)?;
                smtc.SetIsPreviousEnabled(true)?;
                smtc.SetIsStopEnabled(true)?;

                let pending = Arc::clone(&self.pending);
                let cb = Arc::new(wake_cb);
                let handler = TypedEventHandler::<
                    SystemMediaTransportControls,
                    SystemMediaTransportControlsButtonPressedEventArgs,
                >::new(move |_sender, args| {
                    if let Some(args) = args
                        && let Ok(btn) = args.Button()
                    {
                        let cmd = match btn {
                            SystemMediaTransportControlsButton::Play => Some(SmtcCommand::Play),
                            SystemMediaTransportControlsButton::Pause => Some(SmtcCommand::Pause),
                            SystemMediaTransportControlsButton::Next => Some(SmtcCommand::Next),
                            SystemMediaTransportControlsButton::Previous => {
                                Some(SmtcCommand::Previous)
                            }
                            SystemMediaTransportControlsButton::Stop => Some(SmtcCommand::Stop),
                            _ => None,
                        };
                        if let Some(c) = cmd {
                            if let Ok(mut q) = pending.lock() {
                                q.push(c);
                            }
                            cb(c);
                        }
                    }
                    Ok(())
                });
                let _ = smtc.ButtonPressed(&handler)?;
                Ok(smtc)
            })();

            if let Ok(smtc) = init_res {
                self.controls = Some(smtc);
            }
        }

        pub fn drain_commands(&self) -> Vec<SmtcCommand> {
            self.pending.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
        }

        pub fn update_playback_status(&mut self, playing: bool, has_track: bool) {
            let key = (playing, has_track);
            if self.last_playing == Some(key) {
                return;
            }
            self.last_playing = Some(key);
            let Some(ref smtc) = self.controls else {
                return;
            };
            let status = if !has_track {
                MediaPlaybackStatus::Stopped
            } else if playing {
                MediaPlaybackStatus::Playing
            } else {
                MediaPlaybackStatus::Paused
            };
            let _ = smtc.SetPlaybackStatus(status);
        }

        pub fn update_metadata(
            &mut self,
            path: Option<&Path>,
            title: &str,
            artist: &str,
            album: &str,
        ) {
            let key = (
                path.map(Path::to_path_buf),
                title.to_owned(),
                artist.to_owned(),
                album.to_owned(),
            );
            if self.last_key.as_ref() == Some(&key) {
                return;
            }
            self.last_key = Some(key);

            let Some(ref smtc) = self.controls else {
                return;
            };
            let Ok(updater) = smtc.DisplayUpdater() else {
                return;
            };
            let _ = updater.ClearAll();
            let _ = updater.SetType(MediaPlaybackType::Music);
            if let Ok(music) = updater.MusicProperties() {
                let _ = music.SetTitle(&HSTRING::from(title));
                let _ = music.SetArtist(&HSTRING::from(artist));
                let _ = music.SetAlbumTitle(&HSTRING::from(album));
            }
            let _ = updater.Update();
        }
    }
}

#[cfg(windows)]
pub use win_smtc::SmtcController;

#[cfg(not(windows))]
#[derive(Default)]
pub struct SmtcController;

#[cfg(not(windows))]
impl SmtcController {
    pub fn new() -> Self {
        Self
    }
    pub fn init(
        &mut self,
        _hwnd_raw: isize,
        _wake_cb: impl Fn(SmtcCommand) + Send + Sync + 'static,
    ) {
    }
    pub fn drain_commands(&self) -> Vec<SmtcCommand> {
        Vec::new()
    }
    pub fn update_playback_status(&mut self, _playing: bool, _has_track: bool) {}
    pub fn update_metadata(
        &mut self,
        _path: Option<&Path>,
        _title: &str,
        _artist: &str,
        _album: &str,
    ) {
    }
}
