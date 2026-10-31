//! `moemusicplayer-spectrum.lnk` beside the exe: opens the spectrogram window (`--spectrum`), and files dropped on it
//! (Windows appends their paths) load as A and B. A .lnk holds absolute paths, so the exe checks it on every start
//! and rebuilds it when it is missing or points elsewhere; a correct one is left untouched (its mtime too).
//! Release builds only: a debug exe under `target\debug` is not something to launch from Explorer.

use std::path::{Path, PathBuf};

pub const SHORTCUT_FILE_NAME: &str = "moemusicplayer-spectrum.lnk";
pub const SHORTCUT_ARGUMENTS: &str = "--spectrum";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutSpec {
    pub target: PathBuf,
    pub arguments: String,
    pub working_directory: PathBuf,
    pub icon: PathBuf,
    pub icon_index: i32,
}

impl ShortcutSpec {
    pub fn for_exe(exe: &Path) -> Option<Self> {
        let directory = exe.parent()?;
        Some(Self {
            target: exe.to_path_buf(),
            arguments: SHORTCUT_ARGUMENTS.to_owned(),
            working_directory: directory.to_path_buf(),
            icon: exe.to_path_buf(),
            icon_index: 0,
        })
    }
}

/// Windows paths compare case-insensitively, ignoring a trailing separator.
fn same_path(a: &Path, b: &Path) -> bool {
    let normalize = |path: &Path| {
        path.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .replace('/', "\\")
            .to_lowercase()
    };
    normalize(a) == normalize(b)
}

/// Whether the shortcut must be (re)written: missing or unreadable (`None`), or any field differs.
pub fn needs_rebuild(existing: Option<&ShortcutSpec>, wanted: &ShortcutSpec) -> bool {
    let Some(existing) = existing else {
        return true;
    };
    !(same_path(&existing.target, &wanted.target)
        && existing.arguments.trim() == wanted.arguments
        && same_path(&existing.working_directory, &wanted.working_directory)
        && same_path(&existing.icon, &wanted.icon)
        && existing.icon_index == wanted.icon_index)
}

/// On a background thread: never blocks start-up; a failure (read-only folder…) is only logged.
pub fn ensure_beside_current_exe() {
    if cfg!(debug_assertions) {
        return;
    }
    std::thread::spawn(|| {
        if let Err(error) = ensure_beside_current_exe_now() {
            eprintln!("spectrum shortcut: {error}");
        }
    });
}

fn ensure_beside_current_exe_now() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let wanted = ShortcutSpec::for_exe(&exe).ok_or("exe has no folder")?;
    let link = wanted.working_directory.join(SHORTCUT_FILE_NAME);
    let _com = com::Apartment::enter()?;
    let existing = if link.is_file() {
        com::read(&link).ok()
    } else {
        None
    };
    if needs_rebuild(existing.as_ref(), &wanted) {
        com::write(&link, &wanted)?;
    }
    Ok(())
}

mod com {
    use super::ShortcutSpec;
    use std::path::{Path, PathBuf};
    use windows::core::{Interface, HSTRING};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, SHGetPathFromIDListW, ShellLink};

    pub struct Apartment;
    impl Apartment {
        pub fn enter() -> Result<Self, String> {
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                .ok()
                .map_err(|error| error.to_string())?;
            Ok(Self)
        }
    }
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    fn text(buffer: &[u16]) -> String {
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        String::from_utf16_lossy(&buffer[..end])
    }

    fn new_link() -> Result<IShellLinkW, String> {
        unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
            .map_err(|error| error.to_string())
    }

    pub fn read(path: &Path) -> Result<ShortcutSpec, String> {
        let error = |error: windows::core::Error| error.to_string();
        let link = new_link()?;
        unsafe {
            link.cast::<IPersistFile>()
                .map_err(error)?
                .Load(&HSTRING::from(path.as_os_str()), STGM_READ)
                .map_err(error)?;
            let pidl = link.GetIDList().map_err(error)?;
            // MAX_PATH: what SHGetPathFromIDListW fills.
            let mut target = [0u16; 260];
            let found = SHGetPathFromIDListW(pidl, &mut target).as_bool();
            CoTaskMemFree(Some(pidl as *const _));
            if !found {
                return Err("shortcut has no file target".into());
            }
            let mut arguments = vec![0u16; 32768];
            link.GetArguments(&mut arguments).map_err(error)?;
            let mut directory = vec![0u16; 32768];
            link.GetWorkingDirectory(&mut directory).map_err(error)?;
            let mut icon = vec![0u16; 32768];
            let mut icon_index = 0;
            link.GetIconLocation(&mut icon, &mut icon_index)
                .map_err(error)?;
            Ok(ShortcutSpec {
                target: PathBuf::from(text(&target)),
                arguments: text(&arguments),
                working_directory: PathBuf::from(text(&directory)),
                icon: PathBuf::from(text(&icon)),
                icon_index,
            })
        }
    }

    pub fn write(path: &Path, spec: &ShortcutSpec) -> Result<(), String> {
        let error = |error: windows::core::Error| error.to_string();
        let link = new_link()?;
        unsafe {
            link.SetPath(&HSTRING::from(spec.target.as_os_str()))
                .map_err(error)?;
            link.SetArguments(&HSTRING::from(spec.arguments.as_str()))
                .map_err(error)?;
            link.SetWorkingDirectory(&HSTRING::from(spec.working_directory.as_os_str()))
                .map_err(error)?;
            link.SetIconLocation(&HSTRING::from(spec.icon.as_os_str()), spec.icon_index)
                .map_err(error)?;
            link.SetDescription(&HSTRING::from("MoeMusicPlayer spectrogram"))
                .map_err(error)?;
            link.cast::<IPersistFile>()
                .map_err(error)?
                .Save(&HSTRING::from(path.as_os_str()), true)
                .map_err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{needs_rebuild, ShortcutSpec, SHORTCUT_ARGUMENTS};
    use std::path::Path;

    fn wanted() -> ShortcutSpec {
        ShortcutSpec::for_exe(Path::new(r"C:\APP\Moe\release\moemusicplayer.exe")).unwrap()
    }

    #[test]
    fn spec_targets_the_exe_with_spectrum_in_its_folder() {
        let spec = wanted();
        assert_eq!(spec.arguments, SHORTCUT_ARGUMENTS);
        assert_eq!(spec.working_directory, Path::new(r"C:\APP\Moe\release"));
        assert_eq!(spec.icon, spec.target);
    }

    #[test]
    fn missing_or_different_shortcuts_are_rebuilt_and_equal_ones_kept() {
        let wanted = wanted();
        assert!(needs_rebuild(None, &wanted));
        assert!(!needs_rebuild(Some(&wanted), &wanted));
        let mut same = wanted.clone();
        same.target = r"c:\app\moe\RELEASE\MoeMusicPlayer.exe".into();
        same.working_directory = r"C:\APP\Moe\release\".into();
        assert!(!needs_rebuild(Some(&same), &wanted));
        let moved = ShortcutSpec::for_exe(Path::new(r"D:\Portable\moemusicplayer.exe")).unwrap();
        assert!(needs_rebuild(Some(&moved), &wanted));
        for change in [
            |s: &mut ShortcutSpec| s.arguments = String::new(),
            |s: &mut ShortcutSpec| s.working_directory = r"C:\".into(),
            |s: &mut ShortcutSpec| s.icon = r"C:\other.ico".into(),
            |s: &mut ShortcutSpec| s.icon_index = 1,
        ] {
            let mut existing = wanted.clone();
            change(&mut existing);
            assert!(needs_rebuild(Some(&existing), &wanted));
        }
    }

    #[test]
    fn written_shortcut_reads_back_as_up_to_date() {
        let directory =
            std::env::temp_dir().join(format!("moe-spectrum-lnk-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let exe = std::env::current_exe().unwrap();
        let mut wanted = ShortcutSpec::for_exe(&exe).unwrap();
        wanted.working_directory = directory.clone();
        let link = directory.join(super::SHORTCUT_FILE_NAME);
        let _com = super::com::Apartment::enter().unwrap();
        super::com::write(&link, &wanted).unwrap();
        let read = super::com::read(&link).unwrap();
        let _ = std::fs::remove_dir_all(&directory);
        assert!(!needs_rebuild(Some(&read), &wanted), "{read:?}");
    }
}
