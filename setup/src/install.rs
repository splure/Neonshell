//! What installing and uninstalling change on the PC. Runs with admin rights.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_EXPAND_SZ, REG_SZ, RegType};
use winreg::{RegKey, RegValue};

pub const APP: &str = "Neonshell";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const WINDOW_EXE: &str = "neonshell-window.exe";
pub const UNINSTALL_EXE: &str = "neonshell-uninstall.exe";

/// Opens the window in C:\; also found by name in the Start menu's search.
const NCMD_EXE: &str = "ncmd.exe";

const FILES: [(&str, &[u8]); 5] = [
    ("neonshell.exe", include_bytes!(concat!(env!("OUT_DIR"), "/neonshell.exe"))),
    (WINDOW_EXE, include_bytes!(concat!(env!("OUT_DIR"), "/neonshell-window.exe"))),
    (NCMD_EXE, include_bytes!(concat!(env!("OUT_DIR"), "/ncmd.exe"))),
    ("LICENSE", include_bytes!("../../LICENSE")),
    ("JetBrainsMono-OFL.txt", include_bytes!("../../window/assets/OFL.txt")),
];

/// Where everything goes. The tests use other places.
pub struct Places {
    pub dir: PathBuf,
    start_menu: PathBuf,
    /// Holds `Path`.
    environment: (RegKey, String),
    /// Lists the app in Windows' settings.
    entry: (RegKey, String),
}

impl Places {
    pub fn system() -> io::Result<Self> {
        let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
        let windows = r"SOFTWARE\Microsoft\Windows\CurrentVersion";
        let program_files: String = machine.open_subkey(windows)?.get_value("ProgramFilesDir")?;
        let folders = machine.open_subkey(format!(r"{windows}\Explorer\Shell Folders"))?;
        let start_menu: String = folders.get_value("Common Programs")?;
        Ok(Self {
            dir: Path::new(&program_files).join(APP),
            start_menu: start_menu.into(),
            environment: (
                RegKey::predef(HKEY_LOCAL_MACHINE),
                r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment".into(),
            ),
            entry: (machine, format!(r"{windows}\Uninstall\{APP}")),
        })
    }

    pub fn installed_version(&self) -> Option<String> {
        self.entry.0.open_subkey(&self.entry.1).ok()?.get_value("DisplayVersion").ok()
    }

    /// Each Start menu shortcut and the program it opens.
    fn shortcuts(&self) -> [(PathBuf, &'static str); 2] {
        [(APP, WINDOW_EXE), ("ncmd", NCMD_EXE)]
            .map(|(name, exe)| (self.start_menu.join(format!("{name}.lnk")), exe))
    }

    pub fn install(&self, make_shortcut: impl Fn(&Path, &Path) -> io::Result<()>) -> io::Result<()> {
        if FILES.iter().any(|(_, bytes)| bytes.is_empty()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        fs::create_dir_all(&self.dir)?;
        self.check_not_running()?;
        for (name, bytes) in FILES {
            fs::write(self.dir.join(name), bytes)?;
        }
        fs::copy(std::env::current_exe()?, self.dir.join(UNINSTALL_EXE))?;
        for (shortcut, exe) in self.shortcuts() {
            make_shortcut(&shortcut, &self.dir.join(exe))?;
        }
        self.edit_path(with_entry)?;
        self.register()
    }

    /// Removes only what `install` made, so anything else in the folder survives.
    /// `remove_self` has to deal with the uninstaller, which is running.
    pub fn uninstall(&self, remove_self: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
        self.check_not_running()?;
        self.edit_path(without_entry)?;
        for (shortcut, _) in self.shortcuts() {
            ignore_missing(fs::remove_file(shortcut))?;
        }
        for (name, _) in FILES {
            ignore_missing(fs::remove_file(self.dir.join(name)))?;
        }
        ignore_missing(remove_self(&self.dir.join(UNINSTALL_EXE)))?;
        ignore_missing(self.entry.0.delete_subkey_all(&self.entry.1))?;
        // Fails if the user keeps files there, which is fine.
        let _ = fs::remove_dir(&self.dir);
        Ok(())
    }

    /// Windows refuses to open a running program for writing. Checked before changing anything.
    fn check_not_running(&self) -> io::Result<()> {
        for (name, _) in FILES {
            ignore_missing(OpenOptions::new().write(true).open(self.dir.join(name)).map(drop))?;
        }
        Ok(())
    }

    fn register(&self) -> io::Result<()> {
        let (key, _) = self.entry.0.create_subkey(&self.entry.1)?;
        let file = |name: &str| self.dir.join(name).display().to_string();
        let size: usize = FILES.iter().map(|(_, bytes)| bytes.len()).sum();
        key.set_value("DisplayName", &APP)?;
        key.set_value("DisplayVersion", &VERSION)?;
        key.set_value("DisplayIcon", &file(WINDOW_EXE))?;
        key.set_value("Publisher", &"splure")?;
        key.set_value("InstallLocation", &self.dir.display().to_string())?;
        key.set_value("UninstallString", &format!("\"{}\"", file(UNINSTALL_EXE)))?;
        // The uninstaller is a copy of the installer, which contains the files again.
        key.set_value("EstimatedSize", &((2 * size / 1024) as u32))?;
        key.set_value("NoModify", &1u32)?;
        key.set_value("NoRepair", &1u32)
    }

    /// Changes PATH in place, keeping its registry type and `%VARIABLES%` as they are.
    fn edit_path(&self, edit: fn(&str, &str) -> Option<String>) -> io::Result<()> {
        let key = self.environment.0.open_subkey_with_flags(&self.environment.1, KEY_READ | KEY_WRITE)?;
        let (path, kind) = match key.get_raw_value("Path") {
            Ok(value) => (decode(&value)?, value.vtype),
            Err(err) if err.kind() == io::ErrorKind::NotFound => (String::new(), REG_EXPAND_SZ),
            Err(err) => return Err(err),
        };
        match edit(&path, &self.dir.display().to_string()) {
            Some(path) => key.set_raw_value("Path", &encode(&path, kind)),
            None => Ok(()),
        }
    }
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Strict, because a PATH that was misread must never be written back.
fn decode(value: &RegValue) -> io::Result<String> {
    if !matches!(value.vtype, REG_SZ | REG_EXPAND_SZ) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let units: Vec<u16> =
        value.bytes.as_chunks().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    let text = String::from_utf16(&units).map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(text.trim_end_matches('\0').into())
}

fn encode(text: &str, vtype: RegType) -> RegValue<'static> {
    let bytes: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    RegValue { bytes: bytes.into(), vtype }
}

fn is_entry(entry: &str, dir: &str) -> bool {
    entry.trim().trim_matches('"').trim_end_matches('\\').eq_ignore_ascii_case(dir)
}

/// Returns None when nothing needs to change.
fn with_entry(path: &str, dir: &str) -> Option<String> {
    if path.split(';').any(|entry| is_entry(entry, dir)) {
        return None;
    }
    let gap = if path.is_empty() || path.ends_with(';') { "" } else { ";" };
    Some(format!("{path}{gap}{dir}"))
}

fn without_entry(path: &str, dir: &str) -> Option<String> {
    let kept: Vec<&str> = path.split(';').filter(|entry| !is_entry(entry, dir)).collect();
    let kept = kept.join(";");
    (kept != path).then_some(kept)
}

#[cfg(test)]
mod tests {
    use winreg::enums::HKEY_CURRENT_USER;

    use super::*;

    const DIR: &str = r"C:\Program Files\Neonshell";

    #[test]
    fn path_entries() {
        let added = with_entry(r"%SystemRoot%;C:\a b", DIR).unwrap();
        assert_eq!(added, r"%SystemRoot%;C:\a b;C:\Program Files\Neonshell");
        assert_eq!(with_entry(&added, DIR), None);
        assert_eq!(with_entry(r"c:\program files\neonshell\;x", DIR), None);
        assert_eq!(with_entry("x;", DIR).unwrap(), format!("x;{DIR}"));
        assert_eq!(without_entry(&added, DIR).unwrap(), r"%SystemRoot%;C:\a b");
        assert_eq!(without_entry(r"C:\Program Files\Neonshell2;;x", DIR), None);
    }

    /// Everything but the files themselves, on a throwaway registry key and folder.
    #[test]
    fn changes_are_undone() {
        let root = PathBuf::from(env!("OUT_DIR")).join("setup test");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("menu")).unwrap();
        let user = || RegKey::predef(HKEY_CURRENT_USER);
        let key_name = format!(r"Software\NeonshellSetupTest{}", std::process::id());
        let (key, _) = user().create_subkey(&key_name).unwrap();
        let original = r"%SystemRoot%\system32;C:\größe";
        key.set_raw_value("Path", &encode(original, REG_EXPAND_SZ)).unwrap();
        let places = Places {
            dir: root.join(APP),
            start_menu: root.join("menu"),
            environment: (user(), key_name.clone()),
            entry: (user(), format!(r"{key_name}\Entry")),
        };
        let read = || {
            let value = key.get_raw_value("Path").unwrap();
            (decode(&value).unwrap(), value.vtype)
        };

        fs::create_dir_all(&places.dir).unwrap();
        for name in ["neonshell.exe", UNINSTALL_EXE, "mine.txt"] {
            fs::write(places.dir.join(name), "x").unwrap();
        }
        for (shortcut, _) in places.shortcuts() {
            fs::write(shortcut, "x").unwrap();
        }
        places.edit_path(with_entry).unwrap();
        places.register().unwrap();
        assert_eq!(read(), (format!("{original};{}", places.dir.display()), REG_EXPAND_SZ));
        assert_eq!(places.installed_version().as_deref(), Some(VERSION));

        // A program that is in use stops everything before any change.
        {
            use std::os::windows::fs::OpenOptionsExt;
            let path = places.dir.join("neonshell.exe");
            let _busy = OpenOptions::new().read(true).share_mode(1).open(path).unwrap();
            let err = places.uninstall(|path| fs::remove_file(path)).unwrap_err();
            assert_eq!(err.raw_os_error(), Some(32));
            assert!(places.installed_version().is_some());
        }

        places.uninstall(|path| fs::remove_file(path)).unwrap();
        assert_eq!(read(), (original.into(), REG_EXPAND_SZ));
        assert_eq!(places.installed_version(), None);
        assert!(places.shortcuts().iter().all(|(shortcut, _)| !shortcut.exists()));
        let left: Vec<_> = fs::read_dir(&places.dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["mine.txt"]);

        user().delete_subkey_all(&key_name).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }
}
