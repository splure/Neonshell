//! The few things that need Windows calls.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    IShellLinkW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_HIDE, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows::core::{Interface, PCWSTR, w};

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// Windows wraps ordinary error codes in an HRESULT; this unwraps them again.
fn os_error(err: &windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(err.code().0 & 0xffff)
}

/// Runs this program again with admin rights, waits for it and returns its exit code.
pub fn run_as_admin(argument: &str) -> io::Result<u32> {
    let exe = wide(std::env::current_exe()?);
    let argument = wide(argument);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(argument.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    let mut code = 0;
    // SAFETY: the strings outlive the call, and the handle is closed exactly once.
    unsafe {
        ShellExecuteExW(&mut info).map_err(|err| os_error(&err))?;
        WaitForSingleObject(info.hProcess, INFINITE);
        let result = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        result.map_err(|err| os_error(&err))?;
    }
    Ok(code)
}

pub fn make_shortcut(shortcut: &Path, target: &Path) -> io::Result<()> {
    let (shortcut, target) = (wide(shortcut), wide(target));
    // SAFETY: plain COM calls on this thread; the strings outlive them.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let make = || {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(PCWSTR(target.as_ptr()))?;
            link.cast::<IPersistFile>()?.Save(PCWSTR(shortcut.as_ptr()), true)
        };
        make().map_err(|err| os_error(&err))
    }
}

/// Lets programs that are already running, such as Explorer, pick up the new PATH.
pub fn announce_path_change() {
    // SAFETY: the string is static, and the timeout keeps a hung program from blocking this.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(w!("Environment").as_ptr() as isize),
            SMTO_ABORTIFHUNG,
            1000,
            None,
        );
    }
}

/// A running program cannot be deleted but can be moved, so it goes to the system's temporary
/// folder and is deleted from there at the next restart.
pub fn remove_running(exe: &Path) -> io::Result<()> {
    let temp = Path::new(&std::env::var_os("SystemRoot").unwrap_or(r"C:\Windows".into())).join("Temp");
    let moved = temp.join(format!("neonshell-uninstall-{}.exe", std::process::id()));
    std::fs::rename(exe, &moved)?;
    let moved = wide(moved);
    // SAFETY: the string outlives the call. If this fails, the file merely stays in Temp.
    let _ = unsafe { MoveFileExW(PCWSTR(moved.as_ptr()), None, MOVEFILE_DELAY_UNTIL_REBOOT) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_points_at_its_target() {
        let shortcut = Path::new(env!("OUT_DIR")).join("a b.lnk");
        let _ = std::fs::remove_file(&shortcut);
        make_shortcut(&shortcut, Path::new(r"C:\Windows\explorer.exe")).unwrap();
        let bytes = std::fs::read(&shortcut).unwrap();
        let target = br"C:\Windows\explorer.exe";
        assert!(bytes.windows(target.len()).any(|part| part.eq_ignore_ascii_case(target)));

        let missing = Path::new(env!("OUT_DIR")).join("no such folder").join("a.lnk");
        assert!(make_shortcut(&missing, &shortcut).is_err());
    }
}
