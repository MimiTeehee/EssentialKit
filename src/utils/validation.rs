//! Checks on text the user can type.

/// Longest full path that every Windows program can open.
pub const MAX_PATH: usize = 259;
const MAX_NAME: usize = 255;

/// Why Windows would refuse `name` as a filename, or change it.
pub fn filename_problem(name: &str) -> Option<String> {
    if let Some(bad) = name.chars().find(|c| r#"<>:"/\|?*"#.contains(*c)) {
        return Some(format!("Windows doesn't allow {bad} in a filename."));
    }
    if name.chars().any(char::is_control) {
        return Some("It has an invisible control character.".to_owned());
    }
    if name.ends_with(['.', ' ']) {
        return Some("It can't end with a dot or a space.".to_owned());
    }
    if name.starts_with(' ') {
        return Some("It can't start with a space.".to_owned());
    }
    if name.encode_utf16().count() > MAX_NAME {
        return Some(format!("It is longer than {MAX_NAME} characters."));
    }
    if super::filesystem::safe_component(name) != name {
        return Some("Windows reserves this name for itself.".to_owned());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_filenames_are_explained() {
        for name in ["a/b.wav", "a?.wav", "a\t.wav", "a.wav ", "a.", " a.wav", "NUL.wav", ""] {
            assert!(filename_problem(name).is_some(), "{name:?}");
        }
        assert!(filename_problem(&"é".repeat(256)).is_some());
        for name in ["CLAP - ONE.wav", "Été.wav", ".wav", "a.b.c"] {
            assert_eq!(filename_problem(name), None, "{name:?}");
        }
    }
}
