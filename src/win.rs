//! The few Windows calls the app needs.

use std::io;
use std::net::TcpStream;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawSocket;
use std::path::Path;
use std::ptr;
use std::time::Duration;
use windows_sys::Win32::Foundation::{GlobalFree, LocalFree, SYSTEMTIME};
use windows_sys::Win32::Networking::WinSock::{POLLRDNORM, WSAPOLLFD, WSAPoll};
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::GetCurrentProcess;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Encrypts or decrypts with the key Windows keeps for the signed-in user.
pub fn dpapi(data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: ptr::null_mut() };
    let f = CRYPTPROTECT_UI_FORBIDDEN;
    // SAFETY: `input` outlives the call and is not written to; on success `output` is a
    // LocalAlloc'ed buffer of `cbData` bytes that we copy and free.
    unsafe {
        let ok = if encrypt {
            CryptProtectData(&input, ptr::null(), ptr::null(), ptr::null(), ptr::null(), f, &mut output)
        } else {
            CryptUnprotectData(&input, ptr::null_mut(), ptr::null(), ptr::null(), ptr::null(), f, &mut output)
        };
        if ok == 0 {
            return None;
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Some(bytes)
    }
}

/// Opens a web address in the default browser. Anything that is not http(s) is ignored,
/// because links in chat come from strangers.
pub fn open_url(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }
    shell("open", wide(url));
}

/// Shows a folder in Explorer.
pub fn open_folder(folder: &Path) -> bool {
    // Unlike "open", this verb never runs anything.
    shell("explore", folder.as_os_str().encode_wide().chain([0]).collect())
}

/// `target` ends with a zero.
fn shell(verb: &str, target: Vec<u16>) -> bool {
    let verb = wide(verb);
    // SAFETY: both strings are NUL-terminated and live until the call returns.
    let result = unsafe {
        ShellExecuteW(ptr::null_mut(), verb.as_ptr(), target.as_ptr(), ptr::null(), ptr::null(), SW_SHOWNORMAL)
    };
    // Up to 32 are error codes.
    result as usize > 32
}

pub fn set_clipboard(text: &str) -> bool {
    const CF_UNICODETEXT: u32 = 13;
    let text = wide(text);
    // SAFETY: the global block is large enough for `text`; the clipboard owns it after
    // SetClipboardData succeeds, otherwise we free it.
    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let mut ok = false;
        let block = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2);
        if !block.is_null() {
            let target = GlobalLock(block).cast::<u16>();
            if !target.is_null() {
                ptr::copy_nonoverlapping(text.as_ptr(), target, text.len());
                GlobalUnlock(block);
                ok = !SetClipboardData(CF_UNICODETEXT, block).is_null();
            }
            if !ok {
                GlobalFree(block);
            }
        }
        CloseClipboard();
        ok
    }
}

/// Private working set in bytes: the number Task Manager shows as "Memory".
pub fn memory_in_use() -> u64 {
    let mut info = PROCESS_MEMORY_COUNTERS_EX2::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    // SAFETY: the struct is plain data and `size` tells Windows how much it may write.
    unsafe {
        let counters = (&raw mut info).cast::<PROCESS_MEMORY_COUNTERS>();
        if GetProcessMemoryInfo(GetCurrentProcess(), counters, size) == 0 {
            return 0;
        }
    }
    info.PrivateWorkingSetSize as u64
}

/// Hands memory that is not being used right now back to Windows.
pub fn trim_memory() {
    // SAFETY: only affects which of our own pages stay resident.
    unsafe {
        EmptyWorkingSet(GetCurrentProcess());
    }
}

fn now() -> SYSTEMTIME {
    let mut t = SYSTEMTIME::default();
    // SAFETY: Windows fills the struct we own.
    unsafe { GetLocalTime(&mut t) };
    t
}

/// Wall clock as `HH:MM`.
pub fn local_time() -> String {
    let t = now();
    format!("{:02}:{:02}", t.wHour, t.wMinute)
}

/// `YYYY-MM-DD` and `HH:MM:SS`.
pub fn local_date_time() -> (String, String) {
    let t = now();
    (
        format!("{:04}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay),
        format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond),
    )
}

/// Waits until a socket has something to read (data, an error or the end of the connection).
pub fn wait_readable(stream: &TcpStream, timeout: Duration) -> io::Result<bool> {
    let mut poll = WSAPOLLFD { fd: stream.as_raw_socket() as _, events: POLLRDNORM, revents: 0 };
    // SAFETY: one entry, which lives through the call, for a socket that `stream` keeps open.
    match unsafe { WSAPoll(&mut poll, 1, timeout.as_millis().clamp(1, 60_000) as i32) } {
        0 => Ok(false),
        n if n > 0 => Ok(true),
        _ => Err(io::Error::last_os_error()),
    }
}
