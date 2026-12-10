//! File system access: fast folder listing, drives, known folders, opening files.

use std::time::Instant;

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_SYSTEM, FIND_FIRST_EX_LARGE_FETCH, FindClose,
    FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives,
    GetVolumeInformationW, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile, KF_FLAG_DEFAULT,
    SHGetKnownFolderPath, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HSTRING, PCWSTR, w};

use crate::model::{Entry, LocalTime, Sort};
use crate::ui::icons::Icon;
use crate::ui::{Drive, Listing, Place};

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn local(st: &SYSTEMTIME) -> LocalTime {
    LocalTime { year: st.wYear, month: st.wMonth as u8, day: st.wDay as u8, hour: st.wHour as u8, minute: st.wMinute as u8 }
}

pub fn filetime_to_local(ft: &FILETIME) -> LocalTime {
    if ft.dwHighDateTime == 0 && ft.dwLowDateTime == 0 {
        return LocalTime::default();
    }
    let mut utc = SYSTEMTIME::default();
    let mut loc = SYSTEMTIME::default();
    unsafe {
        if FileTimeToSystemTime(ft, &mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc).is_err() {
            return LocalTime::default();
        }
    }
    local(&loc)
}

pub fn today() -> LocalTime {
    local(&unsafe { GetLocalTime() })
}

/// One FindFirstFileExW pass (basic info, large fetch): names, sizes, dates and attributes
/// together, with no per-file stat.
pub fn list_dir(generation: u64, path: String, sort: Sort) -> Listing {
    let start = Instant::now();
    let result = read_dir(&path).map(|mut entries| {
        // Sorting big folders (Temp, Packages…) is real work; keep it off the UI thread.
        crate::model::sort_entries(&mut entries, sort);
        entries
    });
    Listing { generation, path, result, sort, elapsed_ms: start.elapsed().as_secs_f32() * 1000.0 }
}

fn read_dir(path: &str) -> Result<Vec<Entry>, String> {
    let pattern = if path.ends_with('\\') { format!("{path}*") } else { format!("{path}\\*") };
    let pattern = HSTRING::from(pattern);
    let mut data = WIN32_FIND_DATAW::default();
    let handle = unsafe {
        FindFirstFileExW(&pattern, FindExInfoBasic, (&raw mut data).cast(), FindExSearchNameMatch, None, FIND_FIRST_EX_LARGE_FETCH)
    }
    .map_err(|e| format!("Can't open this folder: {}", e.message()))?;

    let mut out = Vec::with_capacity(256);
    loop {
        let name = from_wide(&data.cFileName);
        if name != "." && name != ".." {
            let attrs = data.dwFileAttributes;
            let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
            let mut e = Entry::new(name, is_dir);
            e.size = if is_dir { 0 } else { (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow) };
            e.modified_ticks = (u64::from(data.ftLastWriteTime.dwHighDateTime) << 32) | u64::from(data.ftLastWriteTime.dwLowDateTime);
            e.modified = filetime_to_local(&data.ftLastWriteTime);
            e.created = filetime_to_local(&data.ftCreationTime);
            e.hidden = attrs & FILE_ATTRIBUTE_HIDDEN.0 != 0;
            e.system = attrs & FILE_ATTRIBUTE_SYSTEM.0 != 0;
            e.readonly = attrs & FILE_ATTRIBUTE_READONLY.0 != 0;
            out.push(e);
        }
        if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
            break;
        }
    }
    unsafe {
        let _ = FindClose(handle);
    }
    Ok(out)
}

fn known_folder(id: &GUID) -> Option<String> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

pub fn places() -> Vec<Place> {
    let list: [(&str, &GUID, Icon); 6] = [
        ("Home", &FOLDERID_Profile, Icon::Home),
        ("Desktop", &FOLDERID_Desktop, Icon::Desktop),
        ("Downloads", &FOLDERID_Downloads, Icon::Download),
        ("Documents", &FOLDERID_Documents, Icon::Document),
        ("Pictures", &FOLDERID_Pictures, Icon::Pictures),
        ("Music", &FOLDERID_Music, Icon::Music),
    ];
    list.into_iter().filter_map(|(name, id, icon)| known_folder(id).map(|path| Place { name: name.into(), path, icon })).collect()
}

pub fn home() -> String {
    known_folder(&FOLDERID_Profile).unwrap_or_else(|| "C:\\".into())
}

/// Drive letters with labels and usage. Can block on sleeping network drives, so it runs on
/// a worker thread.
pub fn drives() -> Vec<Drive> {
    const DRIVE_REMOTE: u32 = 4;
    const DRIVE_NO_ROOT_DIR: u32 = 1;
    const DRIVE_UNKNOWN: u32 = 0;
    let mask = unsafe { GetLogicalDrives() };
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).to_ascii_uppercase();
    let mut out = Vec::new();
    for i in 0..26u8 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i) as char;
        let root = format!("{letter}:\\");
        let root_w = HSTRING::from(root.as_str());
        let kind = unsafe { GetDriveTypeW(&root_w) };
        if kind == DRIVE_NO_ROOT_DIR || kind == DRIVE_UNKNOWN {
            continue;
        }
        let mut label_buf = [0u16; 261];
        let has_volume = unsafe { GetVolumeInformationW(&root_w, Some(&mut label_buf), None, None, None, None) }.is_ok();
        if !has_volume {
            // Empty card readers and optical drives.
            continue;
        }
        let mut label = from_wide(&label_buf);
        if label.is_empty() {
            label = if format!("{letter}:") == system {
                "System".into()
            } else if kind == DRIVE_REMOTE {
                "Network".into()
            } else {
                "Local Disk".into()
            };
        }
        let (mut free, mut total) = (0u64, 0u64);
        unsafe {
            let _ = GetDiskFreeSpaceExW(&root_w, Some(&mut free), Some(&mut total), None);
        }
        out.push(Drive { root, label: format!("{label} ({letter}:)"), total, free });
    }
    out
}

/// Opens a file with its default handler. ShellExecute can block for a long time (slow
/// handlers, network paths, "Open with" prompts), so it runs on its own STA thread.
pub fn open(path: String) {
    let _ = std::thread::Builder::new().name("looked-open".into()).spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        ShellExecuteW(None, w!("open"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    });
}
