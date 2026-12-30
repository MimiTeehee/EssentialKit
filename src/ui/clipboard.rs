//! Copying samples to the clipboard and pasting files from it.
//!
//! eframe only knows text and images, and drops a Ctrl+V when the clipboard
//! holds files. So `main.rs` turns its handling off, and [`translate`] does
//! that job for files as well.

use std::{
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use eframe::egui::{Event, Key, Modifiers};

/// Where copied things are kept.
pub enum Clipboard {
    /// The clipboard of the system, once it was needed.
    System(Option<arboard::Clipboard>),
    /// Only inside this app. For tests, which must not change what the user
    /// has copied.
    Private(Vec<PathBuf>),
}

impl Clipboard {
    /// Stays open, because on Linux the content goes away with it.
    fn system(slot: &mut Option<arboard::Clipboard>) -> Result<&mut arboard::Clipboard, String> {
        if slot.is_none() {
            *slot = Some(arboard::Clipboard::new().map_err(|error| error.to_string())?);
        }
        slot.as_mut().ok_or_else(String::new)
    }

    /// The files and folders that were copied, here or in File Explorer.
    pub fn files(&mut self) -> Vec<PathBuf> {
        match self {
            Self::System(slot) => match Self::system(slot) {
                Ok(clipboard) => patiently(|| clipboard.get().file_list()).unwrap_or_default(),
                Err(error) => {
                    tracing::warn!(%error, "clipboard not available");
                    Vec::new()
                }
            },
            Self::Private(files) => files.clone(),
        }
    }

    pub fn set_files(&mut self, files: &[impl AsRef<Path>]) -> Result<(), String> {
        match self {
            Self::System(slot) => {
                let clipboard = Self::system(slot)?;
                patiently(|| clipboard.set().file_list(files)).map_err(|error| error.to_string())
            }
            Self::Private(kept) => {
                *kept = files.iter().map(|file| file.as_ref().to_path_buf()).collect();
                Ok(())
            }
        }
    }

    fn text(&mut self) -> Option<String> {
        match self {
            Self::System(slot) => {
                let clipboard = Self::system(slot).ok()?;
                patiently(|| clipboard.get_text()).ok()
            }
            Self::Private(_) => None,
        }
    }
}

/// Windows lets one program at a time use the clipboard, and others look at it
/// right after every change. Waits up to a fifth of a second for them.
fn patiently<T>(
    mut attempt: impl FnMut() -> Result<T, arboard::Error>,
) -> Result<T, arboard::Error> {
    for _ in 0..10 {
        match attempt() {
            Err(arboard::Error::ClipboardOccupied) => thread::sleep(Duration::from_millis(20)),
            done => return done,
        }
    }
    attempt()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Cut,
    Copy,
    Paste,
}

fn command(modifiers: Modifiers, key: Key) -> Option<Command> {
    let ctrl = modifiers.command_only();
    let shift = modifiers.shift_only();
    match key {
        Key::Cut => Some(Command::Cut),
        Key::Copy => Some(Command::Copy),
        Key::Paste => Some(Command::Paste),
        Key::X if ctrl => Some(Command::Cut),
        Key::C if ctrl => Some(Command::Copy),
        Key::V if ctrl => Some(Command::Paste),
        // The keys from before Ctrl+C, which Windows still knows.
        Key::Delete if shift => Some(Command::Cut),
        Key::Insert if ctrl => Some(Command::Copy),
        Key::Insert if shift => Some(Command::Paste),
        _ => None,
    }
}

/// Turns the keys for cut, copy and paste into the events that text fields
/// expect. Returns whether there was a paste that is not for a text field.
pub fn translate(events: &mut Vec<Event>, clipboard: &mut Clipboard, typing: bool) -> bool {
    let mut paste = false;
    events.retain_mut(|event| {
        let Event::Key { key, modifiers, pressed: true, .. } = event else { return true };
        match command(*modifiers, *key) {
            None => true,
            Some(Command::Cut) => {
                *event = Event::Cut;
                true
            }
            Some(Command::Copy) => {
                *event = Event::Copy;
                true
            }
            Some(Command::Paste) => {
                let text = if typing { clipboard.text() } else { None };
                if let Some(text) = text.filter(|text| !text.is_empty()) {
                    *event = Event::Paste(text.replace("\r\n", "\n"));
                    return true;
                }
                paste = true;
                false
            }
        }
    });
    paste
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(modifiers: Modifiers, key: Key) -> Event {
        Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }
    }

    #[test]
    fn keys_become_clipboard_events() {
        let mut clipboard = Clipboard::Private(Vec::new());
        let mut events = vec![
            press(Modifiers::COMMAND, Key::C),
            press(Modifiers::COMMAND, Key::X),
            press(Modifiers::COMMAND, Key::A),
            press(Modifiers::NONE, Key::V),
            press(Modifiers::NONE, Key::Delete),
        ];
        let others = events[2..].to_vec();
        assert!(!translate(&mut events, &mut clipboard, false));
        assert_eq!(events[..2], [Event::Copy, Event::Cut]);
        assert_eq!(events[2..], others);

        for keys in [(Modifiers::COMMAND, Key::V), (Modifiers::SHIFT, Key::Insert)] {
            let mut events = vec![press(keys.0, keys.1)];
            assert!(translate(&mut events, &mut clipboard, false), "{keys:?}");
            assert!(events.is_empty());
        }
    }
}
