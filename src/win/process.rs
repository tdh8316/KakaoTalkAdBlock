//! Hold the process handle for the scan or cosmetic session. Never report the path.

mod publisher;
mod verification;

use std::{mem::size_of, os::windows::fs::MetadataExt, path::Path, ptr};

use windows::{
    Win32::{
        Foundation::{ERROR_NO_MORE_FILES, FILETIME, HANDLE, WAIT_TIMEOUT},
        Storage::FileSystem::{
            FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW,
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FFI_SIGNATURE, VS_FIXEDFILEINFO,
            VerQueryValueW,
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            RemoteDesktop::ProcessIdToSessionId,
            Threading::{
                GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
                WaitForSingleObject,
            },
            WindowsProgramming::DRIVE_FIXED,
        },
    },
    core::{HRESULT, HSTRING, Owned, PWSTR, Result, w},
};

use crate::cosmetic::discovery::{Image, ImageCheck, ProcessInfo, ProcessKey};

pub(super) struct Process {
    handle: Owned<HANDLE>,
    pub info: ProcessInfo,
}

/// A process can exit or become inaccessible between enumeration and open.
/// Count those candidates separately from errors that invalidate the entire scan.
pub(super) fn discover() -> Result<(Vec<Process>, usize)> {
    let current_session = session(std::process::id())?;
    // SAFETY: The new snapshot is non-inheritable and exclusively owned here.
    let snapshot = unsafe { Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut processes = Vec::new();
    let mut skipped = 0;
    // SAFETY: The live snapshot and correctly sized entry outlive each call.
    let mut result = unsafe { Process32FirstW(*snapshot, &mut entry) };
    loop {
        if let Err(error) = result {
            if error.code() == HRESULT::from_win32(ERROR_NO_MORE_FILES.0) {
                return Ok((processes, skipped));
            }
            return Err(error);
        }
        let name = entry
            .szExeFile
            .split(|&unit| unit == 0)
            .next()
            .unwrap_or_default();
        if let Ok(name) = String::from_utf16(name)
            && let Some(image) = image_name(&name)
        {
            let pid = entry.th32ProcessID;
            match session(pid) {
                Ok(id) if id != current_session => {}
                Ok(_) => match Process::candidate(pid, image) {
                    Some(process) => processes.push(process),
                    None => skipped += 1,
                },
                Err(_) => skipped += 1,
            }
        }
        // SAFETY: Same snapshot and entry buffer as Process32FirstW.
        result = unsafe { Process32NextW(*snapshot, &mut entry) };
    }
}

fn session(pid: u32) -> Result<u32> {
    let mut id = 0;
    // SAFETY: The output is a live, writable session identifier.
    unsafe { ProcessIdToSessionId(pid, &mut id)? };
    Ok(id)
}

fn image_name(name: &str) -> Option<Image> {
    if name.eq_ignore_ascii_case("KakaoTalk.exe") {
        Some(Image::KakaoTalk)
    } else if name.eq_ignore_ascii_case("KakaoTalkUI.exe") {
        Some(Image::KakaoTalkUi)
    } else {
        None
    }
}

impl Process {
    fn candidate(pid: u32, image: Image) -> Option<Self> {
        let (handle, key) = open(pid).ok()?;
        let path = image_path(*handle)?;
        // Check the actual process image, not just a possibly stale snapshot entry.
        let (directory, file) = path.rsplit_once('\\')?;
        if image_name(file)? != image {
            return None;
        }
        let standard_path = standard_directory(directory);
        let version = if standard_path && local_file(&path) {
            product_version(&path)
        } else {
            None
        };
        let process = Self {
            handle,
            info: ProcessInfo {
                key,
                image,
                version,
                standard_path,
            },
        };
        process.is_running().then_some(process)
    }

    pub(super) fn is_running(&self) -> bool {
        // SAFETY: The process handle has SYNCHRONIZE access and remains owned.
        // A failed wait must not be treated as a live process.
        unsafe { WaitForSingleObject(*self.handle, 0) == WAIT_TIMEOUT }
    }

    /// Check the on-disk build once per observation or cosmetic session.
    /// The caller must retain this handle and stop when this process exits.
    pub(super) fn image_check(&self) -> ImageCheck {
        if !self.is_running() {
            return ImageCheck::Rejected;
        }
        let check = image_path(*self.handle).map_or(ImageCheck::Rejected, |path| {
            verification::verify(self.info, &path)
        });
        if self.is_running() {
            check
        } else {
            ImageCheck::Rejected
        }
    }

    #[cfg(test)]
    pub(super) fn for_test() -> Self {
        let (handle, key) = open(std::process::id()).expect("open test process");
        Self {
            handle,
            info: ProcessInfo {
                key,
                image: Image::KakaoTalk,
                version: None,
                standard_path: false,
            },
        }
    }
}

fn open(pid: u32) -> Result<(Owned<HANDLE>, ProcessKey)> {
    // SAFETY: OpenProcess yields a new owned handle, closed once by Owned.
    let handle = unsafe {
        Owned::new(OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            false,
            pid,
        )?)
    };
    let mut created = FILETIME::default();
    // SAFETY: The query handle is live and all four outputs are distinct and writable.
    unsafe {
        GetProcessTimes(
            *handle,
            &mut created,
            &mut FILETIME::default(),
            &mut FILETIME::default(),
            &mut FILETIME::default(),
        )?;
    }
    let created = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    Ok((handle, ProcessKey { pid, created }))
}

fn image_path(handle: HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 32_768];
    let mut len = buf.len() as u32;
    // SAFETY: len is in UTF-16 units and the buffer is live for the query.
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    String::from_utf16(buf.get(..len as usize)?).ok()
}

fn standard_directory(directory: &str) -> bool {
    let Some((drive, rest)) = directory.split_at_checked(3) else {
        return false;
    };
    drive.as_bytes()[0].is_ascii_alphabetic()
        && drive.ends_with(":\\")
        && (rest.eq_ignore_ascii_case(r"Program Files\Kakao\KakaoTalk")
            || rest.eq_ignore_ascii_case(r"Program Files (x86)\Kakao\KakaoTalk"))
}

/// Only called for exact standard paths. Skip mapped drives, reparse points
/// and offline files before asking Windows to read the version resource.
fn local_file(path: &str) -> bool {
    let root = HSTRING::from(&path[..3]);
    // SAFETY: root is a NUL-terminated absolute drive root with a trailing slash.
    if unsafe { GetDriveTypeW(&root) } != DRIVE_FIXED {
        return false;
    }
    let forbidden = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE;
    let mut current = std::path::PathBuf::new();
    for component in Path::new(path).components() {
        current.push(component);
        if !current.is_absolute() {
            continue;
        }
        let Ok(metadata) = current.symlink_metadata() else {
            return false;
        };
        if metadata.file_attributes() & forbidden.0 != 0 {
            return false;
        }
    }
    true
}

fn product_version(path: &str) -> Option<[u16; 4]> {
    let file = HSTRING::from(path);
    // SAFETY: file is an absolute NUL-terminated path and no output is requested.
    let size = unsafe { GetFileVersionInfoSizeW(&file, None) };
    if size == 0 || size > 1024 * 1024 {
        return None;
    }
    let mut bytes = vec![0u8; size as usize];
    // SAFETY: bytes holds exactly size writable bytes for the version resource.
    unsafe { GetFileVersionInfoW(&file, None, size, bytes.as_mut_ptr().cast()) }.ok()?;
    let mut block = ptr::null_mut();
    let mut len = 0;
    // SAFETY: Query the root of a successfully initialized version resource.
    // The returned pointer borrows bytes, which remains alive below.
    let found = unsafe { VerQueryValueW(bytes.as_ptr().cast(), w!("\\"), &mut block, &mut len) };
    if !found.as_bool() {
        return None;
    }
    let offset = (block as usize).checked_sub(bytes.as_ptr() as usize)?;
    let data = bytes.get(offset..)?.get(..len as usize)?;
    if data.len() < size_of::<VS_FIXEDFILEINFO>() {
        return None;
    }
    // SAFETY: The complete fixed structure fits in data, has only integer
    // fields, and read_unaligned does not assume DWORD alignment.
    let info = unsafe { data.as_ptr().cast::<VS_FIXEDFILEINFO>().read_unaligned() };
    let (ms, ls) = (info.dwProductVersionMS, info.dwProductVersionLS);
    (info.dwSignature == VS_FFI_SIGNATURE as u32 && (ms != 0 || ls != 0)).then_some([
        (ms >> 16) as u16,
        ms as u16,
        (ls >> 16) as u16,
        ls as u16,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_image_names_only() {
        assert_eq!(image_name("Kakaotalk.EXE"), Some(Image::KakaoTalk));
        assert_eq!(image_name("kakaotalkui.exe"), Some(Image::KakaoTalkUi));
        for other in ["KakaoTalkHelper.exe", "KakaoTalk.exe.bak", "KakaoTalk"] {
            assert_eq!(image_name(other), None);
        }
    }

    #[test]
    fn nonstandard_directories_are_not_probed_for_versions() {
        assert!(standard_directory(
            r"C:\Program Files (x86)\Kakao\KakaoTalk"
        ));
        assert!(standard_directory(r"d:\PROGRAM FILES\KAKAO\KAKAOTALK"));
        for other in [
            r"\\host\Program Files\Kakao\KakaoTalk",
            r"\\?\C:\Program Files\Kakao\KakaoTalk",
            r"X:\Temp\Kakao\KakaoTalk",
            r"C:\Program Files\Kakao\KakaoTalk\..",
            r"C:Program Files\Kakao\KakaoTalk",
            "",
        ] {
            assert!(!standard_directory(other));
        }
    }

    #[test]
    fn a_reopened_test_process_keeps_its_key_but_fails_the_real_image_check() {
        let process = Process::for_test();
        assert!(process.is_running());
        assert_ne!(process.info.key.created, 0);
        assert_eq!(process.info.key, Process::for_test().info.key);
        assert_eq!(process.image_check(), ImageCheck::Rejected);
        assert!(Process::candidate(std::process::id(), Image::KakaoTalk).is_none());
    }
}
