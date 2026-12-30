//! Resolve FL Studio sample paths on disk, including moved drum folders.
//!
//! Automatically discovers FL Studio's Factory Data, User Data, and Browser
//! Extra Search Folders from the Windows Registry (on Windows) and resolves
//! moved files by filename + longest matching trailing directory path.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

pub const AUDIO_EXTENSIONS: &[&str] = &["wav", "mp3", "ogg", "flac", "aif", "aiff"];

#[derive(Debug, Clone, Default)]
pub struct FlStudioPaths {
    pub factory_data: Option<PathBuf>,
    pub user_data: Option<PathBuf>,
    pub search_dirs: Vec<PathBuf>,
}

fn normalize_key(path: &Path) -> String {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy();
    let stripped = s.strip_prefix(r"\\?\").unwrap_or(&s);
    stripped.to_lowercase()
}

fn clean_abs_path(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    if let Ok(canon) = std::fs::canonicalize(&abs) {
        let s = canon.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
        return canon;
    }
    abs
}

fn dedupe_existing_dirs(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in paths {
        if !p.is_dir() {
            continue;
        }
        let cleaned = clean_abs_path(&p);
        let key = cleaned.to_string_lossy().to_lowercase();
        if seen.insert(key) {
            out.push(cleaned);
        }
    }
    out
}

/// Inspect Windows Registry and standard install paths for FL Studio directories.
pub fn discover_fl_studio_paths() -> FlStudioPaths {
    let mut result = FlStudioPaths::default();
    let mut search_candidates: Vec<PathBuf> = Vec::new();

    #[cfg(windows)]
    {
        use winreg::RegKey;
        use winreg::enums::HKEY_CURRENT_USER;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);

        // 1. Shared install + user data paths
        if let Ok(shared) = hkcu.open_subkey(r"Software\Image-Line\Shared\Paths") {
            if let Ok(install_path) = shared.get_value::<String, _>("Install path") {
                let p = PathBuf::from(install_path.trim());
                if p.is_dir() {
                    result.factory_data = Some(p);
                }
            }
            if let Ok(shared_data) = shared.get_value::<String, _>("Shared data") {
                let base = PathBuf::from(shared_data.trim());
                let fl_user = base.join("FL Studio");
                if fl_user.is_dir() {
                    result.user_data = Some(fl_user);
                } else if base.is_dir() {
                    result.user_data = Some(base);
                }
            }
        }

        // 2. Browser Extra Search Folders from all installed FL Studio versions
        if let Ok(il_key) = hkcu.open_subkey(r"Software\Image-Line") {
            let mut version_keys: Vec<String> = il_key
                .enum_keys()
                .flatten()
                .filter(|k| k.to_ascii_lowercase().starts_with("fl studio"))
                .collect();

            // Prefer newer FL Studio versions first
            version_keys.sort_by(|a, b| b.cmp(a));

            for vkey in version_keys {
                let sp_path = format!(r"Software\Image-Line\{vkey}\Search paths");
                if let Ok(sp_key) = hkcu.open_subkey(&sp_path) {
                    for (_name, value) in sp_key.enum_values().flatten() {
                        let raw = value.to_string();
                        // Format is "C:\Path\To\Folder\,OptionalBrowserLabel"
                        let folder = raw.split(',').next().unwrap_or("").trim();
                        if !folder.is_empty() {
                            search_candidates.push(PathBuf::from(folder));
                        }
                    }
                }
            }
        }
    }

    // Fallback factory/user locations if registry lookup didn't find them
    if result.factory_data.is_none() {
        let il_root = Path::new(r"C:\Program Files\Image-Line");
        if il_root.is_dir()
            && let Ok(entries) = std::fs::read_dir(il_root)
        {
            let mut fl_dirs: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_dir()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.to_ascii_lowercase().starts_with("fl studio"))
                })
                .collect();
            fl_dirs.sort_by(|a, b| b.cmp(a));
            if let Some(newest) = fl_dirs.into_iter().next() {
                result.factory_data = Some(newest);
            }
        }
    }

    if result.user_data.is_none()
        && let Ok(profile) = std::env::var("USERPROFILE")
    {
        let home_fl = PathBuf::from(profile)
            .join("Documents")
            .join("Image-Line")
            .join("FL Studio");
        if home_fl.is_dir() {
            result.user_data = Some(home_fl);
        }
    }

    // Include FL Studio's built-in Packs directory for relocated stock sounds
    if let Some(ref factory) = result.factory_data {
        let packs = factory.join("Data").join("Patches").join("Packs");
        if packs.is_dir() {
            search_candidates.push(packs);
        }
    }

    result.search_dirs = dedupe_existing_dirs(search_candidates);
    result
}

/// Thread-safe (`Sync`) sample path resolver.
/// Build the index once via [`SampleResolver::new`], then call [`SampleResolver::resolve`]
/// concurrently across worker threads.
#[derive(Debug)]
pub struct SampleResolver {
    pub fl_paths: FlStudioPaths,
    pub search_dirs: Vec<PathBuf>,
    by_filename: HashMap<String, Vec<PathBuf>>,
    indexed_file_count: usize,
}

impl SampleResolver {
    pub fn new(extra_search_dirs: &[PathBuf], auto_discover_fl: bool) -> Self {
        let fl_paths = if auto_discover_fl {
            discover_fl_studio_paths()
        } else {
            FlStudioPaths::default()
        };

        // User-provided search dirs take priority over auto-discovered ones
        let mut combined = extra_search_dirs.to_vec();
        combined.extend(fl_paths.search_dirs.iter().cloned());
        let search_dirs = dedupe_existing_dirs(combined);

        let mut resolver = Self {
            fl_paths,
            search_dirs,
            by_filename: HashMap::new(),
            indexed_file_count: 0,
        };
        resolver.build_index();
        resolver
    }

    pub fn indexed_file_count(&self) -> usize {
        self.indexed_file_count
    }

    fn build_index(&mut self) {
        let mut seen_files: HashSet<String> = HashSet::new();

        for root in &self.search_dirs {
            let walker = WalkDir::new(root).into_iter().filter_entry(|entry| {
                if !entry.file_type().is_dir() || entry.depth() == 0 {
                    return true;
                }
                let lower = entry
                    .file_name()
                    .to_str()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                !matches!(
                    lower.as_str(),
                    "backup" | "recorded" | "rendered" | "sliced audio"
                )
            });

            for entry in walker.flatten() {
                if !entry.file_type().is_file() {
                    continue;
                }
                let path = entry.path();
                let is_audio = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|ext| {
                        AUDIO_EXTENSIONS
                            .iter()
                            .any(|allowed| ext.eq_ignore_ascii_case(allowed))
                    });
                if !is_audio {
                    continue;
                }

                let norm = path.to_string_lossy().to_lowercase();
                if !seen_files.insert(norm) {
                    continue;
                }

                if let Some(fname) = path.file_name().and_then(|n| n.to_str()) {
                    self.by_filename
                        .entry(fname.to_lowercase())
                        .or_default()
                        .push(path.to_path_buf());
                }
            }
        }

        self.indexed_file_count = seen_files.len();
    }

    /// Expand `%FLStudioFactoryData%` and `%FLStudioUserData%` placeholders.
    pub fn expand_fl_macros(&self, raw_path: &str) -> String {
        let p = raw_path.replace('/', "\\");
        if let Some(rest) = p.strip_prefix("%FLStudioFactoryData%")
            && let Some(ref factory) = self.fl_paths.factory_data
        {
            return format!("{}{rest}", factory.to_string_lossy());
        }
        if let Some(rest) = p.strip_prefix("%FLStudioUserData%")
            && let Some(ref user) = self.fl_paths.user_data
        {
            return format!("{}{rest}", user.to_string_lossy());
        }
        p
    }

    /// Resolve a raw FLP sample path to an existing file on disk.
    pub fn resolve(&self, raw_path: &str) -> Option<PathBuf> {
        if raw_path.is_empty() {
            return None;
        }

        let expanded = self.expand_fl_macros(raw_path);
        let direct = Path::new(&expanded);
        if direct.is_file() {
            return Some(clean_abs_path(direct));
        }

        let basename = expanded
            .rsplit('\\')
            .next()
            .filter(|s| !s.is_empty())?
            .to_lowercase();

        let candidates = self.by_filename.get(&basename)?;
        if candidates.len() == 1 {
            return Some(clean_abs_path(&candidates[0]));
        }

        // Disambiguate duplicate filenames by longest matching trailing path segments
        let raw_parts: Vec<String> = expanded
            .split('\\')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_lowercase())
            .collect();

        let mut best_path = &candidates[0];
        let mut best_score: usize = 0;

        for cand in candidates {
            let cand_str = cand.to_string_lossy().replace('/', "\\");
            let cand_parts: Vec<String> = cand_str
                .split('\\')
                .filter(|s| !s.is_empty())
                .map(|s| s.to_lowercase())
                .collect();

            let score = raw_parts
                .iter()
                .rev()
                .zip(cand_parts.iter().rev())
                .take_while(|(a, b)| a == b)
                .count();

            if score > best_score {
                best_score = score;
                best_path = cand;
            }
        }

        Some(clean_abs_path(best_path))
    }
}

/// Stable identity key used to merge usage counts across moved paths.
pub fn canonical_sample_key(raw_path: &str, resolved_path: Option<&Path>) -> String {
    if let Some(resolved) = resolved_path {
        return normalize_key(resolved);
    }

    let normalized = raw_path.replace('/', "\\");
    let parts: Vec<String> = normalized
        .trim()
        .split('\\')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase())
        .collect();

    if parts.len() >= 2 {
        format!(
            "unresolved::{}\\{}",
            parts[parts.len() - 2],
            parts[parts.len() - 1]
        )
    } else {
        format!("unresolved::{}", normalized.trim().to_lowercase())
    }
}

/// Find the user's preferred "Drums" directory from FL Studio's Browser Extra Search Folders
/// (or a nearby sibling `Drums` folder), so generated kits show up right in FL Studio's Browser.
pub fn find_preferred_drums_dir(
    search_dirs: &[PathBuf],
    flp_dir: Option<&Path>,
) -> Option<PathBuf> {
    // 1. Exact folder name "drums" inside FL Studio search paths (skipping FL's factory Packs)
    for dir in search_dirs {
        if !dir.is_dir() {
            continue;
        }
        let lower_full = dir.to_string_lossy().to_lowercase();
        if lower_full.contains(r"\image-line\") {
            continue;
        }
        if let Some(name) = dir.file_name().and_then(|n| n.to_str())
            && name.eq_ignore_ascii_case("drums")
        {
            return Some(dir.clone());
        }
    }

    // 2. Folder name containing "drum" (e.g. "Drumkits", "Drum Kits", "My Drums")
    for dir in search_dirs {
        if !dir.is_dir() {
            continue;
        }
        let lower_full = dir.to_string_lossy().to_lowercase();
        if lower_full.contains(r"\image-line\") {
            continue;
        }
        if let Some(name) = dir.file_name().and_then(|n| n.to_str())
            && name.to_ascii_lowercase().contains("drum")
        {
            return Some(dir.clone());
        }
    }

    // 3. A direct "Drums" subfolder inside one of the search dirs
    for dir in search_dirs {
        let sub = dir.join("Drums");
        if sub.is_dir() {
            return Some(sub);
        }
    }

    // 4. Sibling "Drums" folder near the FLP directory (e.g. Beats\2026\FLPS -> Beats\Drums)
    if let Some(flp) = flp_dir {
        let mut cur = flp.parent();
        for _ in 0..3 {
            let Some(p) = cur else { break };
            let cand = p.join("Drums");
            if cand.is_dir() {
                return Some(cand);
            }
            cur = p.parent();
        }
    }

    // 5. Fallback: first non-factory FL Studio search folder if available
    for dir in search_dirs {
        if !dir.is_dir() {
            continue;
        }
        let lower_full = dir.to_string_lossy().to_lowercase();
        if !lower_full.contains(r"\image-line\") {
            return Some(dir.clone());
        }
    }

    None
}

fn short_folder_label(flp_dir: &Path) -> String {
    let base = flp_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Drumkit");
    let parent_name = flp_dir
        .parent()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str());

    if matches!(base.to_ascii_lowercase().as_str(), "flps" | "flp" | "projects")
        && let Some(p) = parent_name
        && !p.is_empty()
    {
        p.to_string()
    } else {
        base.to_string()
    }
}

/// Suggest the default output folder for a drumkit generated from `flp_dir`,
/// placing it inside the user's FL Studio `Drums` extra search folder when found.
pub fn suggest_kit_output_dir(search_dirs: &[PathBuf], flp_dir: &Path) -> PathBuf {
    let kit_name = format!("EssentialKit_{}", short_folder_label(flp_dir));

    if let Some(drums_dir) = find_preferred_drums_dir(search_dirs, Some(flp_dir)) {
        return drums_dir.join(kit_name);
    }

    if let Some(parent) = flp_dir.parent()
        && parent.is_dir()
    {
        return parent.join(kit_name);
    }

    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(kit_name)
}

/// Suggest the default output folder for a drumkit generated from one or more FLP folders.
pub fn suggest_kit_output_dir_multi(search_dirs: &[PathBuf], flp_dirs: &[PathBuf]) -> PathBuf {
    if flp_dirs.is_empty() {
        if let Some(drums_dir) = find_preferred_drums_dir(search_dirs, None) {
            return drums_dir.join("EssentialKit");
        }
        return std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("EssentialKit");
    }
    if flp_dirs.len() == 1 {
        return suggest_kit_output_dir(search_dirs, &flp_dirs[0]);
    }

    let labels: Vec<String> = flp_dirs.iter().map(|d| short_folder_label(d)).collect();
    let kit_name = if labels.len() == 2 && labels[0].len() + labels[1].len() <= 24 {
        format!("EssentialKit_{}_{}", labels[0], labels[1])
    } else {
        "EssentialKit_Multi".to_string()
    };

    if let Some(drums_dir) = find_preferred_drums_dir(search_dirs, flp_dirs.first().map(PathBuf::as_path)) {
        return drums_dir.join(kit_name);
    }

    if let Some(parent) = flp_dirs[0].parent()
        && parent.is_dir()
    {
        return parent.join(kit_name);
    }

    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(kit_name)
}
