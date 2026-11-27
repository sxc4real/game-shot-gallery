//! 小工具：md5、UNC 剥离、时间、回收站
use md5::{Digest, Md5};
use std::path::Path;
use std::time::UNIX_EPOCH;

pub fn md5_hex(s: &str) -> String {
    let mut h = Md5::new();
    h.update(s.as_bytes());
    let d = h.finalize();
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// 剥离 Windows canonicalize 产生的 `\\?\` / `\\?\UNC\` 前缀，供 Explorer / Shell API 使用
pub fn strip_unc_prefix(p: &Path) -> String {
    let full = p.to_string_lossy().to_string();
    if let Some(rest) = full.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else {
        full.strip_prefix(r"\\?\").unwrap_or(&full).to_string()
    }
}

/// Windows canonicalize 产生的 \\?\ 前缀剥掉，统一小写（前缀比较用）
pub fn norm_lower(p: &Path) -> String {
    let s = p.to_string_lossy().to_string();
    s.strip_prefix(r"\\?\")
        .unwrap_or(&s)
        .to_lowercase()
        .replace('/', "\\")
}

/// 将文件或文件夹移入系统回收站（Windows 原生 SHFileOperationW，不拉起 PowerShell 子进程）
#[cfg(windows)]
pub fn send_to_recycle_bin(p: &Path) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE,
        SHFILEOPSTRUCTW,
    };

    let clean = strip_unc_prefix(p);
    let mut wide: Vec<u16> = OsStr::new(&clean).encode_wide().collect();
    // SHFILEOPSTRUCTW::pFrom 要求以双 NUL 结尾
    wide.push(0);
    wide.push(0);

    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: wide.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    let code = unsafe { SHFileOperationW(&mut op) };
    if code == 0 && op.fAnyOperationsAborted == 0 {
        Ok(())
    } else {
        Err(format!("SHFileOperationW failed (code={code})"))
    }
}

#[cfg(not(windows))]
pub fn send_to_recycle_bin(p: &Path) -> Result<(), String> {
    if p.is_dir() {
        std::fs::remove_dir_all(p).map_err(|e| e.to_string())
    } else {
        std::fs::remove_file(p).map_err(|e| e.to_string())
    }
}

/// 用系统默认浏览器打开外部 HTTPS 链接（避免 WebView2 target="_blank" 弹窗被拦截或空白）
#[cfg(windows)]
pub fn open_external_url(url: &str) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;

    let verb: Vec<u16> = OsStr::new("open").encode_wide().chain(Some(0)).collect();
    let target: Vec<u16> = OsStr::new(url).encode_wide().chain(Some(0)).collect();
    let res = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1, // SW_SHOWNORMAL
        )
    };
    if (res as isize) > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecuteW failed ({})", res as isize))
    }
}

#[cfg(not(windows))]
pub fn open_external_url(url: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// 将 RGB 图像编码为 Windows CF_DIB（BITMAPINFOHEADER + 4 字节对齐的 BGR 自底向上扫描线）
pub fn encode_cf_dib_24bpp(w: u32, h: u32, rgb: &[u8]) -> Result<Vec<u8>, String> {
    if w == 0 || h == 0 || rgb.len() < (w as usize) * (h as usize) * 3 {
        return Err("invalid rgb buffer".into());
    }
    let stride = ((w as usize) * 3 + 3) & !3;
    let img_bytes = stride
        .checked_mul(h as usize)
        .ok_or_else(|| "image too large".to_string())?;
    let mut out = vec![0u8; 40 + img_bytes];
    // BITMAPINFOHEADER (40 bytes)
    out[0..4].copy_from_slice(&40u32.to_le_bytes());
    out[4..8].copy_from_slice(&(w as i32).to_le_bytes());
    out[8..12].copy_from_slice(&(h as i32).to_le_bytes());
    out[12..14].copy_from_slice(&1u16.to_le_bytes()); // biPlanes
    out[14..16].copy_from_slice(&24u16.to_le_bytes()); // biBitCount
    // biCompression = 0 (BI_RGB)
    out[20..24].copy_from_slice(&(img_bytes as u32).to_le_bytes());

    let row_src_len = (w as usize) * 3;
    for y in 0..(h as usize) {
        let src_y = (h as usize) - 1 - y;
        let src = &rgb[src_y * row_src_len..(src_y + 1) * row_src_len];
        let dst = &mut out[40 + y * stride..40 + y * stride + row_src_len];
        for x in 0..(w as usize) {
            dst[x * 3] = src[x * 3 + 2];     // B
            dst[x * 3 + 1] = src[x * 3 + 1]; // G
            dst[x * 3 + 2] = src[x * 3];     // R
        }
    }
    Ok(out)
}

/// 将图片解码并写入 Windows 系统剪贴板（CF_DIB，支持微信/QQ/Discord/画图直接粘贴）
#[cfg(windows)]
pub fn copy_image_to_clipboard(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };

    const CF_DIB: u32 = 8;

    let img = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?
        .decode()
        .map_err(|e| e.to_string())?;
    let rgb = crate::thumbs::apply_orientation(path, img).to_rgb8();
    let dib = encode_cf_dib_24bpp(rgb.width(), rgb.height(), rgb.as_raw())?;

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, dib.len());
        if hmem.is_null() {
            return Err("GlobalAlloc failed".into());
        }
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            GlobalFree(hmem);
            return Err("GlobalLock failed".into());
        }
        std::ptr::copy_nonoverlapping(dib.as_ptr(), ptr, dib.len());
        GlobalUnlock(hmem);

        if OpenClipboard(std::ptr::null_mut()) == 0 {
            GlobalFree(hmem);
            return Err("OpenClipboard failed".into());
        }
        EmptyClipboard();
        let set_ok = !SetClipboardData(CF_DIB, hmem).is_null();
        CloseClipboard();
        if !set_ok {
            GlobalFree(hmem);
            return Err("SetClipboardData failed".into());
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn copy_image_to_clipboard(_path: &Path) -> Result<(), String> {
    Err("unsupported platform".into())
}

pub fn secs(meta: &std::fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn fmt_local_time(t: std::time::SystemTime) -> Option<String> {
    let dt: chrono::DateTime<chrono::Local> = t.into();
    Some(dt.format("%Y-%m-%d %H:%M:%S").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_known() {
        assert_eq!(md5_hex("abc"), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn strip_unc_handles_extended_and_unc() {
        assert_eq!(
            strip_unc_prefix(Path::new(r"\\?\D:\Shots\a.png")),
            r"D:\Shots\a.png"
        );
        assert_eq!(
            strip_unc_prefix(Path::new(r"\\?\UNC\nas\share\a.png")),
            r"\\nas\share\a.png"
        );
        assert_eq!(
            strip_unc_prefix(Path::new(r"D:\Shots\a.png")),
            r"D:\Shots\a.png"
        );
    }

    #[test]
    fn dib_24bpp_aligns_stride_and_flips_bottom_up() {
        // 1x2 image: top pixel red (255,0,0), bottom pixel blue (0,0,255)
        let rgb = [255, 0, 0, 0, 0, 255];
        let dib = encode_cf_dib_24bpp(1, 2, &rgb).unwrap();
        // 1px * 3 = 3 bytes, padded to 4 bytes per row -> 40 + 8 = 48 bytes
        assert_eq!(dib.len(), 48);
        assert_eq!(u32::from_le_bytes(dib[0..4].try_into().unwrap()), 40);
        // Bottom row comes first in CF_DIB: blue -> BGR (255,0,0)
        assert_eq!(&dib[40..43], &[255, 0, 0]);
        // Top row comes second: red -> BGR (0,0,255)
        assert_eq!(&dib[44..47], &[0, 0, 255]);
    }
}
