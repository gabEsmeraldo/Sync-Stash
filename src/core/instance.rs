//! One running Stash per user session. A second launch asks the first to show
//! its window, then exits. macOS already does this for app bundles.

#[cfg(windows)]
mod imp {
    use std::sync::Mutex;

    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
    use windows_sys::core::w;

    /// The event doubles as the lock (it exists while Stash runs) and as the
    /// "show your window" signal. Stored as an address because HANDLE isn't Send.
    static EVENT: Mutex<Option<usize>> = Mutex::new(None);

    pub fn claim(show: bool) -> bool {
        unsafe {
            // Auto-reset, initially unsignalled.
            let event = CreateEventW(std::ptr::null(), 0, 0, w!("Local\\io.github.syncstash.show"));
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            if event.is_null() {
                return true; // Better to run twice than not at all.
            }
            if exists {
                if show {
                    SetEvent(event);
                }
                CloseHandle(event);
                return false;
            }
            *EVENT.lock().unwrap() = Some(event as usize);
            true
        }
    }

    pub fn show_requested() -> bool {
        EVENT
            .lock()
            .unwrap()
            .is_some_and(|e| unsafe { WaitForSingleObject(e as HANDLE, 0) == WAIT_OBJECT_0 })
    }

    pub fn release() {
        if let Some(e) = EVENT.lock().unwrap().take() {
            unsafe { CloseHandle(e as HANDLE) };
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn claim(_show: bool) -> bool {
        true
    }
    pub fn show_requested() -> bool {
        false
    }
    pub fn release() {}
}

/// Become the running instance. Returns false if Stash is already running; with
/// `show`, that instance is asked to open its window.
pub fn claim(show: bool) -> bool {
    imp::claim(show)
}

/// Whether another launch asked for the window since the last call.
pub fn show_requested() -> bool {
    imp::show_requested()
}

/// Give up the claim so a replacement process can start (used after updating).
pub fn release() {
    imp::release()
}
