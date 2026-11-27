//! 后台目录监听（Windows ReadDirectoryChangesW + 防抖增量扫描）
use crate::state::AppState;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// 判断变更文件名是否可能涉及截图或目录变化（忽略隐藏点文件与临时文件）
fn is_relevant_name(name: &str) -> bool {
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    if base.is_empty() || base.starts_with('.') || base.starts_with('$') {
        return false;
    }
    match base.rsplit_once('.') {
        Some((_, ext)) => matches!(
            ext.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "webp" | "bmp"
        ),
        // 无扩展名通常是子文件夹创建/重命名/删除
        None => true,
    }
}

#[cfg(windows)]
fn watch_root(root: PathBuf, stop: Arc<AtomicBool>, dirty_at: Arc<Mutex<Option<Instant>>>) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, INVALID_HANDLE_VALUE,
        WAIT_TIMEOUT,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
        FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME,
        FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_INFORMATION, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent};
    use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResultEx, OVERLAPPED};

    let wide: Vec<u16> = OsStr::new(&root).encode_wide().chain(Some(0)).collect();
    let dir_handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
            std::ptr::null_mut(),
        )
    };
    if dir_handle == INVALID_HANDLE_VALUE {
        return;
    }

    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if event.is_null() {
        unsafe { CloseHandle(dir_handle) };
        return;
    }

    let mut buf = vec![0u8; 32 * 1024];
    let flags =
        FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE;

    while !stop.load(Ordering::Relaxed) {
        unsafe { ResetEvent(event) };
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = event;
        let mut bytes: u32 = 0;

        let ok = unsafe {
            ReadDirectoryChangesW(
                dir_handle,
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                1, // bWatchSubtree: 递归监听游戏子目录
                flags,
                &mut bytes,
                &mut ov,
                None,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err != ERROR_IO_PENDING {
                break;
            }
        }

        loop {
            if stop.load(Ordering::Relaxed) {
                unsafe { CancelIoEx(dir_handle, &ov) };
                break;
            }
            let wait_ok = unsafe { GetOverlappedResultEx(dir_handle, &ov, &mut bytes, 750, 0) };
            if wait_ok != 0 {
                break;
            }
            let err = unsafe { GetLastError() };
            if err == WAIT_TIMEOUT || err == ERROR_IO_INCOMPLETE {
                continue;
            }
            bytes = 0;
            break;
        }

        if stop.load(Ordering::Relaxed) {
            break;
        }

        if bytes > 0 {
            let mut offset = 0usize;
            let mut relevant = false;
            while offset + std::mem::size_of::<FILE_NOTIFY_INFORMATION>() <= bytes as usize {
                let info = unsafe { &*(buf.as_ptr().add(offset) as *const FILE_NOTIFY_INFORMATION) };
                let name_bytes = info.FileNameLength as usize;
                let max_bytes = (bytes as usize)
                    .saturating_sub(offset + std::mem::size_of::<FILE_NOTIFY_INFORMATION>() - 2);
                let slice_u16 = unsafe {
                    std::slice::from_raw_parts(
                        info.FileName.as_ptr(),
                        name_bytes.min(max_bytes) / 2,
                    )
                };
                let fname = String::from_utf16_lossy(slice_u16);
                if is_relevant_name(&fname) {
                    relevant = true;
                    break;
                }
                if info.NextEntryOffset == 0 {
                    break;
                }
                offset += info.NextEntryOffset as usize;
            }
            if relevant {
                if let Ok(mut g) = dirty_at.lock() {
                    *g = Some(Instant::now());
                }
            }
        }
    }

    unsafe {
        CloseHandle(event);
        CloseHandle(dir_handle);
    }
}

#[cfg(not(windows))]
fn watch_root(_root: PathBuf, _stop: Arc<AtomicBool>, _dirty_at: Arc<Mutex<Option<Instant>>>) {}

pub fn start(state: AppState) {
    std::thread::spawn(move || {
        let dirty_at: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
        let mut active_gen = 0u64;
        let mut stop_flag: Option<Arc<AtomicBool>> = None;

        loop {
            let cur_gen = state.watcher_gen();
            if cur_gen != active_gen {
                if let Some(prev) = stop_flag.take() {
                    prev.store(true, Ordering::Relaxed);
                }
                active_gen = cur_gen;
                let flag = Arc::new(AtomicBool::new(false));
                let roots = state
                    .config
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .roots
                    .clone();
                for r in roots {
                    let p = PathBuf::from(r);
                    if p.is_dir() {
                        let st_flag = flag.clone();
                        let st_dirty = dirty_at.clone();
                        std::thread::spawn(move || watch_root(p, st_flag, st_dirty));
                    }
                }
                stop_flag = Some(flag);
            }

            let should_scan = {
                let mut g = dirty_at.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(t) = *g {
                    if t.elapsed() >= Duration::from_millis(1200) {
                        *g = None;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };

            if should_scan {
                crate::scan::start(state.clone());
            }

            std::thread::sleep(Duration::from_millis(400));
        }
    });
}
