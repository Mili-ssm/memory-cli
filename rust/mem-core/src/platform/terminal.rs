//! The width of the terminal on standard output (`os.get_terminal_size`, as `shutil.get_terminal_size` calls it).

/// Columns of the terminal standard output is connected to; `None` for a pipe, a file or a terminal of no width.
#[must_use]
pub fn columns() -> Option<usize> {
    measured().filter(|width| *width > 0)
}

#[cfg(unix)]
fn measured() -> Option<usize> {
    let size = rustix::termios::tcgetwinsize(std::io::stdout()).ok()?;
    Some(usize::from(size.ws_col))
}

#[cfg(windows)]
fn measured() -> Option<usize> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Console::{
        CONSOLE_SCREEN_BUFFER_INFO, GetConsoleScreenBufferInfo,
    };
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    #[expect(unsafe_code, reason = "FFI call into the Windows console API")]
    // SAFETY: the handle is this process's standard output and `info` is a live structure the call only fills.
    let read =
        unsafe { GetConsoleScreenBufferInfo(std::io::stdout().as_raw_handle(), &raw mut info) };
    let window = info.srWindow;
    (read != 0)
        .then(|| usize::try_from(i32::from(window.Right) - i32::from(window.Left) + 1).ok())
        .flatten()
}
