//! Windows Shell keeps pinned icons separately from WM_SETICON. Give Explorer
//! a stable ICO resource and update only shortcuts targeting this executable.
use crate::domain::errors::{BackendError, Result};
use std::path::Path;
use windows::{
    core::{Interface, PCWSTR},
    Win32::{
        Foundation::HWND,
        Storage::EnhancedStorage::{
            PKEY_AppUserModel_RelaunchCommand, PKEY_AppUserModel_RelaunchDisplayNameResource,
            PKEY_AppUserModel_RelaunchIconResource,
        },
        System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READWRITE},
        UI::Shell::{
            IShellLinkW,
            PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow},
            SHChangeNotify, ShellLink, SHCNE_UPDATEITEM, SHCNF_PATHW, SLGP_RAWPATH,
        },
    },
};

fn failure() -> BackendError {
    BackendError::new(
        "STORAGE_FAILED",
        "Windows could not update the application icon",
    )
}
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// A PNG-compressed 256px ICO, supported by the Windows Shell since Vista.
pub fn ico(png: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 1, 0, 32, 0];
    bytes.extend_from_slice(&(png.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&22u32.to_le_bytes());
    bytes.extend_from_slice(png);
    bytes
}

/// Must run on Tauri's main COM apartment. Failures reach the picker instead
/// of silently marking an icon as selected when the OS refused it.
pub fn apply(hwnd: HWND, directory: &Path, id: &str, png: &[u8]) -> Result<()> {
    std::fs::create_dir_all(directory).map_err(|_| failure())?;
    let icon = directory.join(format!("{id}.ico"));
    let bytes = ico(png);
    if std::fs::read(&icon).ok().as_deref() != Some(&bytes) {
        crate::xray::updater::atomic_write(&icon, &bytes)?;
    }
    let exe = std::env::current_exe().map_err(|_| failure())?;
    set_window_resource(hwnd, &exe, &icon)?;
    // Shortcuts have their own icon cache. A new variant has its own filename,
    // so Explorer can invalidate just the changed shortcut, without a cache reset.
    update_shortcuts(&exe, &icon);
    Ok(())
}

fn set_window_resource(hwnd: HWND, exe: &Path, icon: &Path) -> Result<()> {
    let resource = format!("\"{}\",0", icon.display());
    let command = format!("\"{}\"", exe.display());
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd).map_err(|_| failure())?;
        store
            .SetValue(&PKEY_AppUserModel_RelaunchCommand, &command.as_str().into())
            .map_err(|_| failure())?;
        store
            .SetValue(
                &PKEY_AppUserModel_RelaunchDisplayNameResource,
                &"Lumen".into(),
            )
            .map_err(|_| failure())?;
        store
            .SetValue(
                &PKEY_AppUserModel_RelaunchIconResource,
                &resource.as_str().into(),
            )
            .map_err(|_| failure())?;
        store.Commit().map_err(|_| failure())?;
    }
    Ok(())
}

fn update_shortcuts(exe: &Path, icon: &Path) {
    if let Some(roaming) = std::env::var_os("APPDATA") {
        let roaming = std::path::PathBuf::from(roaming);
        shortcuts(
            &roaming.join("Microsoft/Windows/Start Menu/Programs"),
            exe,
            icon,
            2,
        );
        shortcuts(
            &roaming.join("Microsoft/Internet Explorer/Quick Launch/User Pinned/TaskBar"),
            exe,
            icon,
            0,
        );
    }
    if let Some(profile) = std::env::var_os("USERPROFILE") {
        shortcuts(
            &std::path::PathBuf::from(profile).join("Desktop"),
            exe,
            icon,
            0,
        );
    }
}

fn shortcuts(directory: &Path, exe: &Path, icon: &Path, depth: u8) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && depth > 0 {
            shortcuts(&path, exe, icon, depth - 1);
            continue;
        }
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            continue;
        }
        if unsafe { update_shortcut(&path, exe, icon) }.is_err() {
            log::debug!("A Windows shortcut could not update its icon");
        }
    }
}

unsafe fn update_shortcut(path: &Path, exe: &Path, icon: &Path) -> windows::core::Result<()> {
    let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
    let file: IPersistFile = link.cast()?;
    let filename = wide(path);
    file.Load(PCWSTR(filename.as_ptr()), STGM_READWRITE)?;
    let mut target = [0u16; 32768];
    link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
    let end = target.iter().position(|&c| c == 0).unwrap_or(target.len());
    let target = std::path::PathBuf::from(String::from_utf16_lossy(&target[..end]));
    if !target
        .to_string_lossy()
        .eq_ignore_ascii_case(&exe.to_string_lossy())
    {
        return Ok(());
    }
    let mut old_icon = [0u16; 32768];
    let mut index = 0;
    link.GetIconLocation(&mut old_icon, &mut index)?;
    let icon = wide(icon);
    if old_icon[..icon.len()] == icon && index == 0 {
        return Ok(());
    }
    link.SetIconLocation(PCWSTR(icon.as_ptr()), 0)?;
    file.Save(PCWSTR(filename.as_ptr()), true)?;
    SHChangeNotify(
        SHCNE_UPDATEITEM,
        SHCNF_PATHW,
        Some(filename.as_ptr().cast()),
        None,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hidden fixture window exercises the same Shell property store as the
    /// taskbar. No installed shortcut or application window is modified.
    #[test]
    fn shell_resource_and_matching_shortcuts_change_to_the_picked_icon() {
        use windows::{
            core::w,
            Win32::{
                System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
                UI::WindowsAndMessaging::{
                    CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
                },
            },
        };
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let directory = tempfile::tempdir().unwrap();
            let exe = std::env::current_exe().unwrap();
            let icon = directory.path().join("purple.ico");
            std::fs::write(
                &icon,
                ico(include_bytes!("../../icons/variants/purple.png")),
            )
            .unwrap();
            let window = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Lumen icon fixture"),
                WINDOW_STYLE(0),
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            set_window_resource(window, &exe, &icon).unwrap();
            {
                let store: IPropertyStore = SHGetPropertyStoreForWindow(window).unwrap();
                let value = store
                    .GetValue(&PKEY_AppUserModel_RelaunchIconResource)
                    .unwrap();
                let resource = windows::core::BSTR::try_from(&value).unwrap().to_string();
                assert_eq!(resource, format!("\"{}\",0", icon.display()));
            }
            for (name, target) in [
                ("lumen.lnk", exe.clone()),
                ("unrelated.lnk", directory.path().join("other.exe")),
            ] {
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                let target = wide(&target);
                link.SetPath(PCWSTR(target.as_ptr())).unwrap();
                link.SetIconLocation(w!("original.ico"), 0).unwrap();
                let file: IPersistFile = link.cast().unwrap();
                let filename = wide(&directory.path().join(name));
                file.Save(PCWSTR(filename.as_ptr()), true).unwrap();
            }
            shortcuts(directory.path(), &exe, &icon, 0);
            for (name, expected) in [
                ("lumen.lnk", icon.to_string_lossy().to_string()),
                ("unrelated.lnk", "original.ico".to_owned()),
            ] {
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                let file: IPersistFile = link.cast().unwrap();
                let filename = wide(&directory.path().join(name));
                file.Load(PCWSTR(filename.as_ptr()), STGM_READWRITE)
                    .unwrap();
                let mut resource = [0; 32768];
                let mut index = 0;
                link.GetIconLocation(&mut resource, &mut index).unwrap();
                let end = resource.iter().position(|&c| c == 0).unwrap();
                assert_eq!(String::from_utf16_lossy(&resource[..end]), expected);
            }
            DestroyWindow(window).unwrap();
            CoUninitialize();
        }
    }

    #[test]
    fn ico_directory_points_to_the_embedded_png() {
        let png = include_bytes!("../../icons/variants/gold.png");
        let icon = super::ico(png);
        assert_eq!(&icon[..6], &[0, 0, 1, 0, 1, 0]);
        assert_eq!(
            u32::from_le_bytes(icon[14..18].try_into().unwrap()) as usize,
            png.len()
        );
        assert_eq!(u32::from_le_bytes(icon[18..22].try_into().unwrap()), 22);
        assert_eq!(&icon[22..], png);
    }
}
