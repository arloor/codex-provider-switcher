pub use platform::acquire_single_instance;

#[cfg(windows)]
mod platform {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE,
    };
    use windows_sys::Win32::System::Threading::CreateMutexW;

    const MUTEX_NAME: &str = "Local\\CodexProviderSwitcherSingleInstanceMutex";

    pub struct SingleInstanceGuard(HANDLE);

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.0.is_null() {
                    CloseHandle(self.0);
                }
            }
        }
    }

    pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
        let wide: Vec<u16> = OsStr::new(MUTEX_NAME)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, wide.as_ptr());
            if handle.is_null() {
                return Some(SingleInstanceGuard(std::ptr::null_mut()));
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                return None;
            }
            Some(SingleInstanceGuard(handle))
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use crate::settings::app_data_dir;
    use std::fs::{self, File, OpenOptions};

    pub struct SingleInstanceGuard(#[allow(dead_code)] File);

    pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
        let dir = app_data_dir();
        let _ = fs::create_dir_all(&dir);
        let lock_path = dir.join("instance.lock");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&lock_path)
            .ok()?;
        match file.try_lock() {
            Ok(()) => Some(SingleInstanceGuard(file)),
            Err(_) => None,
        }
    }
}
