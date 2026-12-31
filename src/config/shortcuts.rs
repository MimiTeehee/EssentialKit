//! What each keyboard shortcut does, and the keys the user chose for it.

use std::{collections::BTreeMap, fmt, str::FromStr};

use eframe::egui::{Key, Modifiers};
use serde::{Deserialize, Serialize};

use crate::core::module::Module;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    Dashboard,
    FlpScanner,
    FlpPreview,
    FlpOrganizer,
    FlpManager,
    Kit,
    Library,
    BulkRenamer,
    AudioPreview,
    FolderBuilder,
    ImageManager,
    NfoEditor,
    Templates,
    ExportStudio,
    Settings,
    Sidebar,
    Preview,
    NewProject,
    OpenProject,
    Search,
    SelectAll,
    Rename,
    Remove,
    Undo,
    Redo,
    MoveUp,
    MoveDown,
    PlayPause,
    Stop,
}

impl Command {
    pub const ALL: [Self; 29] = [
        Self::Dashboard,
        Self::FlpScanner,
        Self::FlpPreview,
        Self::FlpOrganizer,
        Self::FlpManager,
        Self::Kit,
        Self::Library,
        Self::BulkRenamer,
        Self::AudioPreview,
        Self::FolderBuilder,
        Self::ImageManager,
        Self::NfoEditor,
        Self::Templates,
        Self::ExportStudio,
        Self::Settings,
        Self::Sidebar,
        Self::Preview,
        Self::NewProject,
        Self::OpenProject,
        Self::Search,
        Self::SelectAll,
        Self::Rename,
        Self::Remove,
        Self::Undo,
        Self::Redo,
        Self::MoveUp,
        Self::MoveDown,
        Self::PlayPause,
        Self::Stop,
    ];

    /// The shortcut that opens a page.
    pub const fn page(module: Module) -> Self {
        match module {
            Module::Dashboard => Self::Dashboard,
            Module::FlpScanner => Self::FlpScanner,
            Module::FlpOrganizer => Self::FlpOrganizer,
            Module::FlpManager => Self::FlpManager,
            Module::Kit => Self::Kit,
            Module::Library => Self::Library,
            Module::BulkRenamer => Self::BulkRenamer,
            Module::AudioPreview => Self::AudioPreview,
            Module::FolderBuilder => Self::FolderBuilder,
            Module::ImageManager => Self::ImageManager,
            Module::NfoEditor => Self::NfoEditor,
            Module::Templates => Self::Templates,
            Module::ExportStudio => Self::ExportStudio,
            Module::Settings => Self::Settings,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::FlpPreview => "Browse and preview projects",
            Self::Sidebar => "Collapse or expand the sidebar",
            Self::Preview => "Show or hide the FL Studio preview",
            Self::NewProject => "New project",
            Self::OpenProject => "Open project",
            Self::Search => "Search the library",
            Self::SelectAll => "Select every sample or folder shown",
            Self::Rename => "Rename the selected sample or folder",
            Self::Remove => "Remove what is selected",
            Self::Undo => "Undo a rename, or a change to folders or NFO files",
            Self::Redo => "Redo a change to folders or NFO files",
            Self::MoveUp => "Move the selected folders up",
            Self::MoveDown => "Move the selected folders down",
            Self::PlayPause => "Play or pause the selected sample",
            Self::Stop => "Stop playing",
            page => Module::ALL
                .into_iter()
                .find(|module| Self::page(*module) == page)
                .map_or("", Module::title),
        }
    }

    const fn default_chord(self) -> Chord {
        const CTRL: Modifiers = Modifiers::COMMAND;
        const CTRL_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
        let (modifiers, key) = match self {
            Self::Dashboard => (CTRL, Key::Num1),
            Self::FlpScanner => (CTRL, Key::L),
            Self::FlpPreview => (CTRL_SHIFT, Key::P),
            Self::FlpOrganizer => (CTRL_SHIFT, Key::O),
            Self::FlpManager => (CTRL_SHIFT, Key::M),
            Self::Kit => (CTRL, Key::K),
            Self::Library => (CTRL, Key::Num2),
            Self::BulkRenamer => (CTRL, Key::Num3),
            Self::AudioPreview => (CTRL, Key::Num4),
            Self::FolderBuilder => (CTRL, Key::Num5),
            Self::ImageManager => (CTRL, Key::Num6),
            Self::NfoEditor => (CTRL, Key::Num7),
            Self::Templates => (CTRL, Key::Num8),
            Self::ExportStudio => (CTRL, Key::Num9),
            Self::Settings => (CTRL, Key::Num0),
            Self::Sidebar => (CTRL, Key::B),
            Self::Preview => (CTRL, Key::P),
            Self::NewProject => (CTRL, Key::N),
            Self::OpenProject => (CTRL, Key::O),
            Self::Search => (CTRL, Key::F),
            Self::SelectAll => (CTRL, Key::A),
            Self::Rename => (Modifiers::NONE, Key::F2),
            Self::Remove => (Modifiers::NONE, Key::Delete),
            Self::Undo => (CTRL, Key::Z),
            Self::Redo => (CTRL, Key::Y),
            Self::MoveUp => (Modifiers::ALT, Key::ArrowUp),
            Self::MoveDown => (Modifiers::ALT, Key::ArrowDown),
            Self::PlayPause => (Modifiers::NONE, Key::Space),
            Self::Stop => (Modifiers::SHIFT, Key::Space),
        };
        Chord { ctrl: modifiers.command, shift: modifiers.shift, alt: modifiers.alt, key }
    }
}

/// Keys that are pressed together, written like `Ctrl+Shift+N`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

impl Chord {
    pub fn new(modifiers: Modifiers, key: Key) -> Self {
        let Modifiers { alt, shift, command, .. } = modifiers;
        Self { ctrl: command, shift, alt, key }
    }

    /// Whether the keys would type something, or act on a text field.
    pub fn is_for_typing(self) -> bool {
        let function = self.key.name().strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok());
        !self.ctrl && !self.alt && !function
    }

    /// Why it can't be a shortcut.
    pub fn problem(self) -> Option<&'static str> {
        let plain = !self.ctrl && !self.shift && !self.alt;
        match self.key {
            Key::Escape | Key::Enter | Key::Tab => Some("RUMBLE needs this key for its windows."),
            Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight if plain => {
                Some("The arrow keys go through lists.")
            }
            Key::Home | Key::End if plain => Some("This key goes through lists."),
            Key::F4 if self.alt => Some("Windows closes the app with this."),
            _ => None,
        }
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [(self.ctrl, "Ctrl+"), (self.shift, "Shift+"), (self.alt, "Alt+")] {
            if held {
                f.write_str(name)?;
            }
        }
        f.write_str(self.key.name())
    }
}

impl FromStr for Chord {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        // The last one is the key, which can itself be a plus sign.
        let (held, key) = match text.strip_suffix("++") {
            Some(held) => (held, "+"),
            None => text.rsplit_once('+').filter(|(_, key)| !key.is_empty()).unwrap_or(("", text)),
        };
        let mut chord =
            Self { ctrl: false, shift: false, alt: false, key: Key::from_name(key).ok_or(())? };
        for name in held.split('+').filter(|name| !name.is_empty()) {
            match name {
                "Ctrl" => chord.ctrl = true,
                "Shift" => chord.shift = true,
                "Alt" => chord.alt = true,
                _ => return Err(()),
            }
        }
        Ok(chord)
    }
}

/// Only what differs from the defaults, so that new versions can add more.
/// Empty text is for no keys at all.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "BTreeMap<String, String>", into = "BTreeMap<Command, String>")]
pub struct Shortcuts(BTreeMap<Command, Option<Chord>>);

impl From<BTreeMap<String, String>> for Shortcuts {
    /// Leaves out what can't be understood. One bad line must not cost the
    /// user all other settings.
    fn from(stored: BTreeMap<String, String>) -> Self {
        let mut shortcuts = Self::default();
        for (command, keys) in stored {
            let name = serde::de::value::StrDeserializer::<serde::de::value::Error>::new(&command);
            let Ok(command) = Command::deserialize(name) else { continue };
            let chord = keys.parse::<Chord>().ok().filter(|chord| chord.problem().is_none());
            if chord.is_some() || keys.is_empty() {
                shortcuts.0.insert(command, chord);
            }
        }
        shortcuts
    }
}

impl From<Shortcuts> for BTreeMap<Command, String> {
    fn from(shortcuts: Shortcuts) -> Self {
        let text = |chord: Option<Chord>| chord.map(|chord| chord.to_string()).unwrap_or_default();
        shortcuts.0.into_iter().map(|(command, chord)| (command, text(chord))).collect()
    }
}

impl Shortcuts {
    pub fn get(&self, command: Command) -> Option<Chord> {
        self.0.get(&command).copied().unwrap_or_else(|| Some(command.default_chord()))
    }

    /// Which command these keys are for.
    pub fn user_of(&self, chord: Chord) -> Option<Command> {
        Command::ALL.into_iter().find(|command| self.get(*command) == Some(chord))
    }

    /// Gives keys to a command, and takes them from the one that had them.
    pub fn set(&mut self, command: Command, chord: Option<Chord>) {
        if let Some(other) = chord.and_then(|chord| self.user_of(chord))
            && other != command
        {
            self.0.insert(other, None);
        }
        if chord == Some(command.default_chord()) {
            self.0.remove(&command);
        } else {
            self.0.insert(command, chord);
        }
    }

    pub fn is_default(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_all_different_and_allowed() {
        let shortcuts = Shortcuts::default();
        for command in Command::ALL {
            let chord = shortcuts.get(command).unwrap();
            assert_eq!(shortcuts.user_of(chord), Some(command), "{chord}");
            assert_eq!(chord.problem(), None, "{chord}");
            assert_eq!(chord.to_string().parse(), Ok(chord));
            assert!(!command.label().is_empty());
        }
    }

    #[test]
    fn keys_are_written_and_read() {
        for key in Key::ALL {
            let chord = Chord::new(Modifiers::COMMAND | Modifiers::SHIFT, *key);
            assert_eq!(chord.to_string().parse(), Ok(chord), "{chord}");
        }
        for bad in ["", "Ctrl+", "Ctrl+Nope", "Hyper+A"] {
            assert_eq!(bad.parse::<Chord>(), Err(()), "{bad}");
        }
        assert!("A".parse::<Chord>().unwrap().is_for_typing());
        assert!("Shift+Space".parse::<Chord>().unwrap().is_for_typing());
        assert!(!"F2".parse::<Chord>().unwrap().is_for_typing());
    }

    #[test]
    fn choices_are_kept_and_never_clash() {
        #[derive(Serialize, Deserialize)]
        struct File {
            shortcuts: Shortcuts,
        }
        let mut shortcuts = Shortcuts::default();
        let ctrl_n = "Ctrl+N".parse().ok();
        shortcuts.set(Command::Undo, ctrl_n);
        assert_eq!(shortcuts.get(Command::NewProject), None);
        let text = toml::to_string(&File { shortcuts: shortcuts.clone() }).unwrap();
        assert_eq!(toml::from_str::<File>(&text).unwrap().shortcuts, shortcuts, "{text}");
        shortcuts.set(Command::NewProject, ctrl_n);
        shortcuts.set(Command::Undo, "Ctrl+Z".parse().ok());
        assert!(shortcuts.is_default());

        let text = "[shortcuts]\nundo = \"F5\"\nredo = \"What\"\nold = \"F6\"\nstop = \"Tab\"";
        let read = toml::from_str::<File>(text).unwrap().shortcuts;
        assert_eq!(read.get(Command::Undo), "F5".parse().ok());
        assert_eq!(read.get(Command::Redo), "Ctrl+Y".parse().ok());
        assert_eq!(read.get(Command::Stop), "Shift+Space".parse().ok());
    }
}
