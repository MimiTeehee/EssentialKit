//! Native Win32 OLE Drag-and-Drop (`DoDragDrop` via `IShellFolder::GetUIObjectOf`)
//! matching OpenSound's `dnd.rs` so `.flp` files can be dragged directly from EssentialKit
//! into FL Studio, Windows Explorer, Discord, or any desktop drop target.

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExternalDragOutcome {
    pub dropped: bool,
    pub moved: bool,
}

/// Filters `paths` to existing filesystem items, canonicalizes and strips Windows `\\?\`
/// verbatim prefixes so Win32 `SHParseDisplayName` succeeds across all drop targets
/// (Discord, FL Studio, Explorer), and deduplicates case-insensitively.
pub fn sanitize_drag_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::with_capacity(paths.len());
    for p in paths {
        if p.as_os_str().is_empty() || !p.exists() {
            continue;
        }
        let canon = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
        let cleaned = {
            let s = canon.to_string_lossy().replace('/', "\\");
            if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
                PathBuf::from(format!(r"\\{unc}"))
            } else {
                PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
            }
        };
        let key = cleaned.to_string_lossy();
        if !out
            .iter()
            .any(|existing: &PathBuf| existing.to_string_lossy().eq_ignore_ascii_case(&key))
        {
            out.push(cleaned);
        }
    }
    out
}

/// Keeps only paths sharing the same parent directory as `paths[0]` so
/// `SHBindToParent` + `IShellFolder::GetUIObjectOf` succeeds cleanly.
pub fn same_parent_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let Some(first) = paths.first() else {
        return Vec::new();
    };
    let Some(first_parent) = first.parent() else {
        return vec![first.clone()];
    };
    let parent_str = first_parent.to_string_lossy();
    paths
        .iter()
        .filter(|p| {
            p.parent().is_some_and(|par| par.to_string_lossy().eq_ignore_ascii_case(&parent_str))
        })
        .cloned()
        .collect()
}

#[cfg(windows)]
mod win_dnd {
    use std::{
        ffi::{OsStr, c_void},
        os::windows::ffi::OsStrExt,
        path::PathBuf,
    };

    use windows::{
        Win32::{
            Foundation::{
                BOOL, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS,
                E_NOINTERFACE, HWND, S_OK,
            },
            System::{
                Com::{CoTaskMemFree, IDataObject},
                Ole::{
                    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DoDragDrop, IDropSource,
                    IDropSource_Vtbl, OleInitialize,
                },
                SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS},
            },
            UI::{
                Input::KeyboardAndMouse::ReleaseCapture,
                Shell::{
                    Common::ITEMIDLIST, ILFindLastID, IShellFolder, SHBindToParent,
                    SHParseDisplayName,
                },
            },
        },
        core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR},
    };

    use super::{ExternalDragOutcome, same_parent_paths, sanitize_drag_paths};

    fn to_wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    #[repr(C)]
    struct StaticDropSource {
        vtbl: &'static IDropSource_Vtbl,
    }

    // SAFETY: `StaticDropSource` holds only a `'static` immutable vtable reference.
    unsafe impl Sync for StaticDropSource {}

    unsafe extern "system" fn query_interface(
        this: *mut c_void,
        iid: *const GUID,
        interface: *mut *mut c_void,
    ) -> HRESULT {
        if interface.is_null() {
            return E_NOINTERFACE;
        }
        // SAFETY: `iid` and `interface` are COM out-pointers validated non-null above.
        unsafe {
            if !iid.is_null() && (*iid == IUnknown::IID || *iid == IDropSource::IID) {
                *interface = this;
                S_OK
            } else {
                *interface = std::ptr::null_mut();
                E_NOINTERFACE
            }
        }
    }

    unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
        1
    }

    unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
        1
    }

    unsafe extern "system" fn query_continue_drag(
        _this: *mut c_void,
        escape_pressed: BOOL,
        key_state: MODIFIERKEYS_FLAGS,
    ) -> HRESULT {
        if escape_pressed.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        if (key_state.0 & MK_LBUTTON.0) == 0 {
            return DRAGDROP_S_DROP;
        }
        S_OK
    }

    unsafe extern "system" fn give_feedback(_this: *mut c_void, _effect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }

    static DROP_SOURCE_VTBL: IDropSource_Vtbl = IDropSource_Vtbl {
        base__: IUnknown_Vtbl {
            QueryInterface: query_interface,
            AddRef: add_ref,
            Release: release,
        },
        QueryContinueDrag: query_continue_drag,
        GiveFeedback: give_feedback,
    };

    static DROP_SOURCE_INSTANCE: StaticDropSource = StaticDropSource { vtbl: &DROP_SOURCE_VTBL };

    /// Initiates a native Windows Explorer OLE `DoDragDrop` operation for `paths`.
    pub fn start_external_file_drag(paths: &[PathBuf]) -> ExternalDragOutcome {
        let valid = same_parent_paths(&sanitize_drag_paths(paths));
        if valid.is_empty() {
            return ExternalDragOutcome::default();
        }
        // SAFETY: Win32 Shell / OLE COM calls with checked non-null PIDLs freed via CoTaskMemFree.
        unsafe {
            let _ = OleInitialize(None);
            let _ = ReleaseCapture();

            let first_wide = to_wide(valid[0].as_os_str());
            let mut first_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            if SHParseDisplayName(PCWSTR(first_wide.as_ptr()), None, &mut first_pidl, 0, None)
                .is_err()
                || first_pidl.is_null()
            {
                return ExternalDragOutcome::default();
            }

            let mut full_pidls: Vec<*mut ITEMIDLIST> = vec![first_pidl];
            let mut first_child: *mut ITEMIDLIST = std::ptr::null_mut();
            let parent_res: windows::core::Result<IShellFolder> =
                SHBindToParent(first_pidl, Some(&mut first_child));
            let Ok(parent_folder) = parent_res else {
                CoTaskMemFree(Some(first_pidl.cast()));
                return ExternalDragOutcome::default();
            };

            let mut child_pidls: Vec<*const ITEMIDLIST> = vec![first_child.cast_const()];
            for p in &valid[1..] {
                let w = to_wide(p.as_os_str());
                let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
                if SHParseDisplayName(PCWSTR(w.as_ptr()), None, &mut pidl, 0, None).is_ok()
                    && !pidl.is_null()
                {
                    let last = ILFindLastID(pidl);
                    if !last.is_null() {
                        full_pidls.push(pidl);
                        child_pidls.push(last.cast_const());
                    } else {
                        CoTaskMemFree(Some(pidl.cast()));
                    }
                }
            }

            let data_obj_res: windows::core::Result<IDataObject> =
                parent_folder.GetUIObjectOf(HWND::default(), &child_pidls, None);

            let outcome = if let Ok(data_obj) = data_obj_res {
                let drop_source =
                    IDropSource::from_raw((&raw const DROP_SOURCE_INSTANCE).cast_mut().cast());
                let mut effect = DROPEFFECT::default();
                let hr = DoDragDrop(
                    &data_obj,
                    &drop_source,
                    DROPEFFECT_COPY | DROPEFFECT_LINK,
                    &mut effect,
                );
                let dropped = hr == DRAGDROP_S_DROP && effect.0 != 0;
                ExternalDragOutcome { dropped, moved: false }
            } else {
                ExternalDragOutcome::default()
            };

            for pidl in full_pidls {
                CoTaskMemFree(Some(pidl.cast()));
            }
            outcome
        }
    }
}

#[cfg(windows)]
pub use win_dnd::start_external_file_drag;

#[cfg(not(windows))]
pub fn start_external_file_drag(_paths: &[PathBuf]) -> ExternalDragOutcome {
    ExternalDragOutcome::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_drag_is_a_safe_noop_and_sanitizes_duplicates() {
        assert_eq!(start_external_file_drag(&[]), ExternalDragOutcome::default());
        let dir = tempfile::tempdir().unwrap();
        let f1 = dir.path().join("BeatA.flp");
        let f2 = dir.path().join("BeatB.flp");
        std::fs::write(&f1, b"FLhd").unwrap();
        std::fs::write(&f2, b"FLhd").unwrap();

        let sanitized = sanitize_drag_paths(&[
            PathBuf::new(),
            dir.path().join("missing.flp"),
            f1.clone(),
            dir.path().join("BEATA.FLP"),
            f2.clone(),
        ]);
        assert_eq!(sanitized, vec![f1.clone(), f2.clone()]);
        assert_eq!(same_parent_paths(&sanitized), vec![f1, f2]);
    }
}
