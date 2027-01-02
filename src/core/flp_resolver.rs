//! Read-only FL Studio sample path resolver for `.flp` projects.
//!
//! Discovers FL Studio's Factory Data, User Data, and Browser Extra Search
//! Folders from the Windows Registry (via `windows-sys`) and standard install
//! locations, expands `%FLStudioFactoryData%` / `%FLStudioUserData%` macros,
//! and resolves moved sample paths without touching the disk.
//!
//! When multiple files share a filename and their trailing directory segments
//! do not uniquely identify one file, [`SampleResolver::resolve`] returns
//! [`Resolved::Ambiguous`] instead of picking one silently.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use walkdir::WalkDir;

pub const AUDIO_EXTENSIONS: &[&str] = &["wav", "mp3", "ogg", "flac", "aif", "aiff"];

#[derive(Debug, Clone, Default)]
pub struct FlStudioPaths {
    pub factory_data: Option<PathBuf>,
    pub user_data: Option<PathBuf>,
    pub search_dirs: Vec<PathBuf>,
}

/// Outcome of resolving a raw `.flp` sample reference on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// Uniquely matched to an existing audio file on disk.
    Found(PathBuf),
    /// Multiple audio files matched equally well; the user must choose.
    Ambiguous(Vec<PathBuf>),
    /// Could not be found in the original path or any indexed search folder.
    Missing,
}

impl Resolved {
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Found(path) => Some(path),
            Self::Ambiguous(_) | Self::Missing => None,
        }
    }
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
        std::env::current_dir().map(|cwd| cwd.join(path)).unwrap_or_else(|_| path.to_path_buf())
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

#[cfg(windows)]
mod registry {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;

    use windows_sys::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegEnumKeyExW,
        RegEnumValueW, RegOpenKeyExW, RegQueryValueExW,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        OsString::from(s).encode_wide().chain(Some(0)).collect()
    }

    struct OpenKey(HKEY);

    impl OpenKey {
        fn open_hkcu(subkey: &str) -> Option<Self> {
            let wide = to_wide(subkey);
            let mut handle: HKEY = std::ptr::null_mut();
            // SAFETY: `wide` is NUL-terminated and `handle` is valid out-pointer; opened read-only.
            let status = unsafe {
                RegOpenKeyExW(HKEY_CURRENT_USER, wide.as_ptr(), 0, KEY_READ, &mut handle)
            };
            (status == ERROR_SUCCESS && !handle.is_null()).then_some(Self(handle))
        }

        fn read_string(&self, value_name: &str) -> Option<String> {
            let wide = to_wide(value_name);
            let mut value_type: u32 = 0;
            let mut byte_len: u32 = 0;
            // SAFETY: Querying size first with null data pointer.
            let status = unsafe {
                RegQueryValueExW(
                    self.0,
                    wide.as_ptr(),
                    std::ptr::null_mut(),
                    &mut value_type,
                    std::ptr::null_mut(),
                    &mut byte_len,
                )
            };
            if status != ERROR_SUCCESS
                || byte_len == 0
                || (value_type != REG_SZ && value_type != REG_EXPAND_SZ)
            {
                return None;
            }
            let words = (byte_len as usize).div_ceil(2);
            let mut buf = vec![0u16; words];
            let mut actual_bytes = (words * 2) as u32;
            // SAFETY: `buf` has at least `actual_bytes` capacity.
            let status = unsafe {
                RegQueryValueExW(
                    self.0,
                    wide.as_ptr(),
                    std::ptr::null_mut(),
                    &mut value_type,
                    buf.as_mut_ptr().cast::<u8>(),
                    &mut actual_bytes,
                )
            };
            if status != ERROR_SUCCESS {
                return None;
            }
            let used_words = (actual_bytes as usize / 2).min(buf.len());
            let end = buf[..used_words].iter().position(|&c| c == 0).unwrap_or(used_words);
            Some(OsString::from_wide(&buf[..end]).to_string_lossy().into_owned())
        }

        fn enum_subkeys(&self) -> Vec<String> {
            let mut out = Vec::new();
            let mut index: u32 = 0;
            loop {
                let mut name = [0u16; 260];
                let mut len = name.len() as u32;
                // SAFETY: Valid buffer and length pointers for read-only key enumeration.
                let status = unsafe {
                    RegEnumKeyExW(
                        self.0,
                        index,
                        name.as_mut_ptr(),
                        &mut len,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    )
                };
                if status == ERROR_NO_MORE_ITEMS {
                    break;
                }
                index += 1;
                if status == ERROR_SUCCESS {
                    let s =
                        OsString::from_wide(&name[..len as usize]).to_string_lossy().into_owned();
                    out.push(s);
                }
                if index > 1024 {
                    break;
                }
            }
            out
        }

        fn enum_string_values(&self) -> Vec<String> {
            let mut out = Vec::new();
            let mut index: u32 = 0;
            loop {
                let mut name = [0u16; 260];
                let mut name_len = name.len() as u32;
                let mut value_type: u32 = 0;
                let mut data = [0u16; 1024];
                let mut data_bytes = (data.len() * 2) as u32;
                // SAFETY: Valid buffers for read-only value enumeration.
                let status = unsafe {
                    RegEnumValueW(
                        self.0,
                        index,
                        name.as_mut_ptr(),
                        &mut name_len,
                        std::ptr::null_mut(),
                        &mut value_type,
                        data.as_mut_ptr().cast::<u8>(),
                        &mut data_bytes,
                    )
                };
                if status == ERROR_NO_MORE_ITEMS {
                    break;
                }
                index += 1;
                if status == ERROR_SUCCESS && (value_type == REG_SZ || value_type == REG_EXPAND_SZ)
                {
                    let used = (data_bytes as usize / 2).min(data.len());
                    let end = data[..used].iter().position(|&c| c == 0).unwrap_or(used);
                    let s = OsString::from_wide(&data[..end]).to_string_lossy().into_owned();
                    out.push(s);
                }
                if index > 1024 {
                    break;
                }
            }
            out
        }
    }

    impl Drop for OpenKey {
        fn drop(&mut self) {
            // SAFETY: Handle came from `RegOpenKeyExW` and is closed once.
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    pub fn read_fl_paths() -> (Option<PathBuf>, Option<PathBuf>, Vec<PathBuf>) {
        let mut factory_data = None;
        let mut user_data = None;
        let mut search_candidates = Vec::new();

        if let Some(shared) = OpenKey::open_hkcu(r"Software\Image-Line\Shared\Paths") {
            if let Some(install_path) = shared.read_string("Install path") {
                let p = PathBuf::from(install_path.trim());
                if p.is_dir() {
                    factory_data = Some(p);
                }
            }
            if let Some(shared_data) = shared.read_string("Shared data") {
                let base = PathBuf::from(shared_data.trim());
                let fl_user = base.join("FL Studio");
                if fl_user.is_dir() {
                    user_data = Some(fl_user);
                } else if base.is_dir() {
                    user_data = Some(base);
                }
            }
        }

        if let Some(il_key) = OpenKey::open_hkcu(r"Software\Image-Line") {
            let mut version_keys: Vec<String> = il_key
                .enum_subkeys()
                .into_iter()
                .filter(|k| k.to_ascii_lowercase().starts_with("fl studio"))
                .collect();
            version_keys.sort_by(|a, b| b.cmp(a));

            for vkey in version_keys {
                let sp_path = format!(r"Software\Image-Line\{vkey}\Search paths");
                if let Some(sp_key) = OpenKey::open_hkcu(&sp_path) {
                    for raw in sp_key.enum_string_values() {
                        // Format is "C:\Path\To\Folder\,OptionalBrowserLabel"
                        let folder = raw.split(',').next().unwrap_or("").trim();
                        if !folder.is_empty() {
                            search_candidates.push(PathBuf::from(folder));
                        }
                    }
                }
            }
        }

        (factory_data, user_data, search_candidates)
    }
}

/// Inspect Windows Registry (read-only) and standard install paths for FL Studio directories.
pub fn discover_fl_studio_paths() -> FlStudioPaths {
    let mut result = FlStudioPaths::default();
    let mut search_candidates: Vec<PathBuf> = Vec::new();

    #[cfg(windows)]
    {
        let (factory, user, reg_dirs) = registry::read_fl_paths();
        result.factory_data = factory;
        result.user_data = user;
        search_candidates.extend(reg_dirs);
    }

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
        let home_fl = PathBuf::from(profile).join("Documents").join("Image-Line").join("FL Studio");
        if home_fl.is_dir() {
            result.user_data = Some(home_fl);
        }
    }

    if let Some(ref factory) = result.factory_data {
        let packs = factory.join("Data").join("Patches").join("Packs");
        if packs.is_dir() {
            search_candidates.push(packs);
        }
    }

    result.search_dirs = dedupe_existing_dirs(search_candidates);
    result
}

/// Thread-safe (`Sync`) read-only sample path resolver with interned directory prefixes.
#[derive(Debug)]
pub struct SampleResolver {
    pub fl_paths: FlStudioPaths,
    pub search_dirs: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
    by_filename: HashMap<Box<str>, Vec<(u32, Box<str>)>>,
    indexed_file_count: usize,
}

type CachedResolver = (Vec<PathBuf>, bool, Arc<SampleResolver>);

fn resolver_cache() -> &'static Mutex<Option<CachedResolver>> {
    static CACHE: OnceLock<Mutex<Option<CachedResolver>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

pub fn invalidate_resolver_cache() {
    *resolver_cache().lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Returns a shared cached [`SampleResolver`] for `(search_dirs, auto_discover_fl)`,
/// avoiding re-walking large sample libraries across Preview, Scanner, and Organizer.
pub fn cached_sample_resolver(search_dirs: &[PathBuf], auto_discover_fl: bool) -> Arc<SampleResolver> {
    {
        let guard = resolver_cache().lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((ref dirs, auto, ref res)) = *guard
            && dirs.as_slice() == search_dirs
            && auto == auto_discover_fl
        {
            return Arc::clone(res);
        }
    }
    let fresh = Arc::new(SampleResolver::new(search_dirs, auto_discover_fl));
    let mut guard = resolver_cache().lock().unwrap_or_else(PoisonError::into_inner);
    *guard = Some((search_dirs.to_vec(), auto_discover_fl, Arc::clone(&fresh)));
    fresh
}

impl SampleResolver {
    pub fn new(extra_search_dirs: &[PathBuf], auto_discover_fl: bool) -> Self {
        let fl_paths =
            if auto_discover_fl { discover_fl_studio_paths() } else { FlStudioPaths::default() };
        Self::with_fl_paths(extra_search_dirs, fl_paths)
    }

    pub fn with_fl_paths(extra_search_dirs: &[PathBuf], fl_paths: FlStudioPaths) -> Self {
        let mut combined = extra_search_dirs.to_vec();
        combined.extend(fl_paths.search_dirs.iter().cloned());
        let search_dirs = dedupe_existing_dirs(combined);

        let mut resolver = Self {
            fl_paths,
            search_dirs,
            dirs: Vec::new(),
            by_filename: HashMap::new(),
            indexed_file_count: 0,
        };
        resolver.build_index();
        resolver
    }

    pub fn indexed_file_count(&self) -> usize {
        self.indexed_file_count
    }

    #[inline]
    fn entry_path(&self, dir_idx: u32, name: &str) -> PathBuf {
        self.dirs[dir_idx as usize].join(name)
    }

    fn build_index(&mut self) {
        let mut dir_indices: HashMap<String, u32> = HashMap::new();
        let mut last_dir: Option<(PathBuf, u32)> = None;
        let mut seen_files: HashSet<(u32, Box<str>)> = HashSet::new();

        for root in &self.search_dirs {
            let walker = WalkDir::new(root).into_iter().filter_entry(|entry| {
                if !entry.file_type().is_dir() || entry.depth() == 0 {
                    return true;
                }
                let lower = entry.file_name().to_str().unwrap_or("").to_ascii_lowercase();
                !matches!(lower.as_str(), "backup" | "recorded" | "rendered" | "sliced audio")
            });

            for entry in walker.flatten() {
                if !entry.file_type().is_file() {
                    continue;
                }
                let path = entry.path();
                let is_audio = path.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
                    AUDIO_EXTENSIONS.iter().any(|allowed| ext.eq_ignore_ascii_case(allowed))
                });
                if !is_audio {
                    continue;
                }
                let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let Some(parent) = path.parent() else {
                    continue;
                };

                let dir_idx = if let Some((ref prev_dir, idx)) = last_dir
                    && prev_dir.as_path() == parent
                {
                    idx
                } else {
                    let parent_key = parent.to_string_lossy().to_lowercase();
                    let idx = if let Some(&existing) = dir_indices.get(&parent_key) {
                        existing
                    } else {
                        let Ok(new_idx) = u32::try_from(self.dirs.len()) else {
                            continue;
                        };
                        self.dirs.push(parent.to_path_buf());
                        dir_indices.insert(parent_key, new_idx);
                        new_idx
                    };
                    last_dir = Some((parent.to_path_buf(), idx));
                    idx
                };

                let lower_name: Box<str> = fname.to_lowercase().into_boxed_str();
                if !seen_files.insert((dir_idx, lower_name.clone())) {
                    continue;
                }

                self.by_filename
                    .entry(lower_name)
                    .or_default()
                    .push((dir_idx, fname.to_owned().into_boxed_str()));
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

    /// Resolve a raw `.flp` sample path to an existing file on disk, or report
    /// ambiguity / missing explicitly.
    pub fn resolve(&self, raw_path: &str) -> Resolved {
        if raw_path.is_empty() {
            return Resolved::Missing;
        }

        let expanded = self.expand_fl_macros(raw_path);
        let direct = Path::new(&expanded);
        if direct.is_file() {
            return Resolved::Found(clean_abs_path(direct));
        }

        let Some(basename) = expanded.rsplit('\\').next().filter(|s| !s.is_empty()) else {
            return Resolved::Missing;
        };
        let basename = basename.to_lowercase();

        let Some(candidates) = self.by_filename.get(basename.as_str()) else {
            return Resolved::Missing;
        };
        if candidates.len() == 1 {
            let (dir_idx, ref name) = candidates[0];
            return Resolved::Found(self.entry_path(dir_idx, name));
        }

        // Score every candidate by longest matching trailing path segments.
        let raw_parts: Vec<String> =
            expanded.split('\\').filter(|s| !s.is_empty()).map(str::to_lowercase).collect();

        let mut best_score: usize = 0;
        let mut best: Vec<PathBuf> = Vec::new();

        for (dir_idx, name) in candidates {
            let dir_str = self.dirs[*dir_idx as usize].to_string_lossy();
            let score = raw_parts
                .iter()
                .rev()
                .zip(
                    std::iter::once(name.as_ref()).chain(
                        dir_str
                            .rsplit(['\\', '/'])
                            .filter(|s| !s.is_empty()),
                    ),
                )
                .take_while(|(a, b)| {
                    if b.is_ascii() {
                        a.eq_ignore_ascii_case(b)
                    } else {
                        a.as_str() == b.to_lowercase()
                    }
                })
                .count();

            if score > best_score {
                best_score = score;
                best.clear();
                best.push(self.entry_path(*dir_idx, name));
            } else if score == best_score {
                best.push(self.entry_path(*dir_idx, name));
            }
        }

        if best.len() == 1 {
            return Resolved::Found(best.remove(0));
        }

        best.sort();
        best.dedup();
        if best.len() == 1 { Resolved::Found(best.remove(0)) } else { Resolved::Ambiguous(best) }
    }
}

/// Stable identity key used to merge usage counts across moved paths.
pub fn canonical_sample_key(raw_path: &str, resolved: &Resolved) -> String {
    if let Resolved::Found(path) = resolved {
        return normalize_key(path);
    }

    let normalized = raw_path.replace('/', "\\");
    let parts: Vec<String> =
        normalized.trim().split('\\').filter(|s| !s.is_empty()).map(str::to_lowercase).collect();

    if parts.len() >= 2 {
        format!("unresolved::{}\\{}", parts[parts.len() - 2], parts[parts.len() - 1])
    } else {
        format!("unresolved::{}", normalized.trim().to_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn disambiguates_by_parent_and_flags_ambiguous_ties() {
        let dir = tempfile::tempdir().unwrap();
        let f1 = dir.path().join("KitOne").join("Snares").join("hit.wav");
        let f2 = dir.path().join("KitTwo").join("Kicks").join("hit.wav");
        let tie_a = dir.path().join("PackA").join("Kicks").join("same.wav");
        let tie_b = dir.path().join("PackB").join("Kicks").join("same.wav");
        for file in [&f1, &f2, &tie_a, &tie_b] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"DATA").unwrap();
        }

        let resolver = SampleResolver::new(&[dir.path().to_path_buf()], false);

        assert_eq!(
            resolver.resolve(r"D:\Old\KitOne\Snares\hit.wav"),
            Resolved::Found(clean_abs_path(&f1))
        );
        assert_eq!(
            resolver.resolve(r"D:\Old\KitTwo\Kicks\hit.wav"),
            Resolved::Found(clean_abs_path(&f2))
        );
        // PackC\Kicks\same.wav ties equally against PackA\Kicks\same.wav and PackB\Kicks\same.wav.
        match resolver.resolve(r"D:\Old\PackC\Kicks\same.wav") {
            Resolved::Ambiguous(paths) => assert_eq!(paths.len(), 2),
            other => panic!("expected Ambiguous, got {other:?}"),
        }
        assert_eq!(resolver.resolve(r"D:\Old\Missing\ghost.wav"), Resolved::Missing);
    }

    #[test]
    fn expands_fl_studio_macros() {
        let dir = tempfile::tempdir().unwrap();
        let factory = dir.path().join("FL");
        let stock = factory.join("Data").join("Patches").join("Packs").join("Kick.wav");
        fs::create_dir_all(stock.parent().unwrap()).unwrap();
        fs::write(&stock, b"STOCK").unwrap();

        let resolver = SampleResolver::with_fl_paths(
            &[],
            FlStudioPaths { factory_data: Some(factory), user_data: None, search_dirs: Vec::new() },
        );
        assert_eq!(
            resolver.resolve(r"%FLStudioFactoryData%\Data\Patches\Packs\Kick.wav"),
            Resolved::Found(clean_abs_path(&stock))
        );
    }
}
