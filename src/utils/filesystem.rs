//! Filesystem helpers shared by every module that touches disk.

use std::{
    ffi::OsString,
    fs::{self, File},
    io::{self, Write},
    path::Path,
    process::Command,
};

/// Replaces `path` with `contents` so that a crash leaves either the old file
/// or the new one, never half of each. Creates parent folders as needed.
pub fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let mut temp_name = OsString::from(name);
    temp_name.push(format!(".{}.tmp", std::process::id()));
    let temp = path.with_file_name(temp_name);

    let written = File::create(&temp).and_then(|mut file| {
        file.write_all(contents)?;
        file.sync_all()
    });
    let result = written.and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        // Best effort: the original error is the one worth reporting.
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Creates a file that did not exist before, adding " (2)", " (3)" and so on to
/// the name while it is taken. Returns the file and the name it got.
pub fn create_unique(folder: &Path, name: &str) -> io::Result<(File, String)> {
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    let mut candidate = name.to_owned();
    let mut number = 2;
    loop {
        // Checking and creating in one step leaves no gap for another program.
        match File::create_new(folder.join(&candidate)) {
            Ok(file) => return Ok((file, candidate)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                candidate = format!("{stem} ({number}){extension}");
                number += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Turns any text into a name Windows accepts for a file or folder.
pub fn safe_component(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect();
    // Windows drops trailing dots and spaces, so two names could collide.
    let cleaned = cleaned.trim_end_matches(['.', ' ']);
    let base = cleaned.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let numbered = |prefix: &str| {
        base.strip_prefix(prefix).is_some_and(|rest| matches!(rest.as_bytes(), [b'1'..=b'9']))
    };
    let reserved = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || numbered("COM")
        || numbered("LPT");
    if cleaned.is_empty() || reserved { format!("_{cleaned}") } else { cleaned.to_owned() }
}

/// Opens the system file browser with `path` selected.
pub fn reveal(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer has its own quoting rules, which the usual ones break.
        let argument = format!("/select,\"{}\"", path.display());
        Command::new("explorer").raw_arg(argument).spawn().map(drop)
    }
    #[cfg(not(windows))]
    open_folder(path.parent().unwrap_or(path))
}

/// Shows a folder in the system file browser, creating it first if needed.
pub fn open_folder(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)?;
    let program = if cfg!(windows) { "explorer" } else { "xdg-open" };
    Command::new(program).arg(path).spawn().map(drop)
}

/// Opens a file with its system default application (e.g. launching an `.flp` in FL Studio).
pub fn open_default(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // `cmd /C start "" "<path>"` opens with the registered shell association.
        let arg = format!("/C start \"\" \"{}\"", path.display());
        Command::new("cmd").raw_arg(arg).spawn().map(drop)
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(path).spawn().map(drop)
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(path).spawn().map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_write_leaves_the_target_alone() {
        let dir = tempfile::tempdir().unwrap();
        // A folder in the way makes the final rename fail.
        let target = dir.path().join("taken");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep.txt"), "keep").unwrap();
        assert!(write_atomic(&target, b"new").is_err());
        assert_eq!(fs::read_to_string(target.join("keep.txt")).unwrap(), "keep");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "no temp file left behind");
    }

    #[test]
    fn unique_names_never_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        for expected in ["Kick.wav", "Kick (2).wav", "Kick (3).wav"] {
            let (mut file, name) = create_unique(dir.path(), "Kick.wav").unwrap();
            file.write_all(expected.as_bytes()).unwrap();
            assert_eq!(name, expected);
        }
        assert_eq!(fs::read_to_string(dir.path().join("Kick.wav")).unwrap(), "Kick.wav");
    }

    #[test]
    fn names_are_made_safe_for_windows() {
        for (name, expected) in [
            ("Kick 1.wav", "Kick 1.wav"),
            ("a:b?.wav", "a_b_.wav"),
            ("..", "_"),
            ("con.wav", "_con.wav"),
            ("COM3", "_COM3"),
            ("Compact", "Compact"),
            ("Kit. ", "Kit"),
        ] {
            assert_eq!(safe_component(name), expected, "{name}");
        }
    }
}
