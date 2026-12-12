//! Per-user tray preferences. A read never creates a folder, file or registry key.

use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Write},
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
};

use serde::{Deserialize, Serialize};
use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS},
        System::{
            Com::CoTaskMemFree,
            Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE,
                REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE, RegCreateKeyExW, RegDeleteValueW,
                RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
            },
        },
        UI::Shell::{FOLDERID_LocalAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    },
    core::{Owned, PCWSTR, w},
};

const FILE: &str = "settings.toml";
const SCHEMA: u32 = 1;
const MAX_BYTES: u64 = 16 * 1024;
const INVALID: &str = "설정 파일의 형식이나 버전을 확인해 주세요.";
const READ_ERROR: &str = "사용자 설정을 읽을 수 없습니다.";
const SAVE_ERROR: &str = "사용자 설정을 저장할 수 없습니다.";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    schema_version: u32,
    cosmetic: Cosmetic,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cosmetic {
    enabled: bool,
}

fn directory() -> Result<PathBuf, String> {
    // SAFETY: The folder ID is static. The default flags do not create the folder.
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) }
        .map_err(|_| "사용자 설정 폴더를 찾을 수 없습니다.")?;
    // SAFETY: The shell returned a NUL-terminated, task-allocated path. Copy
    // the UTF-16 units before freeing the allocation exactly once.
    let path = unsafe {
        let path = OsString::from_wide(raw.as_wide());
        CoTaskMemFree(Some(raw.0.cast()));
        path
    };
    Ok(PathBuf::from(path).join("KakaoTalkAdBlock"))
}

pub(super) fn load() -> Result<bool, String> {
    load_from(&directory()?)
}

fn load_from(dir: &Path) -> Result<bool, String> {
    let file = match File::open(dir.join(FILE)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(READ_ERROR.into()),
    };
    let mut text = String::new();
    file.take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| READ_ERROR)?;
    if text.len() as u64 > MAX_BYTES {
        return Err(INVALID.into());
    }
    let settings: Settings = toml::from_str(&text).map_err(|_| INVALID)?;
    if settings.schema_version != SCHEMA {
        return Err(INVALID.into());
    }
    Ok(settings.cosmetic.enabled)
}

pub(super) fn save(enabled: bool) -> Result<(), String> {
    save_to(&directory()?, enabled)
}

fn save_to(dir: &Path, enabled: bool) -> Result<(), String> {
    // Don't replace unreadable preferences or a newer schema with our subset.
    load_from(dir)?;
    let text = toml::to_string(&Settings {
        schema_version: SCHEMA,
        cosmetic: Cosmetic { enabled },
    })
    .map_err(|_| SAVE_ERROR)?;
    fs::create_dir_all(dir).map_err(|_| SAVE_ERROR)?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let temp = dir.join(format!(
        ".settings-{}-{}.tmp",
        process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = File::create_new(&temp).map_err(|_| SAVE_ERROR)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|_| file.sync_all());
    drop(file);
    // Both paths are in the same directory. Never delete the destination first.
    if written
        .and_then(|_| fs::rename(&temp, dir.join(FILE)))
        .is_err()
    {
        let _ = fs::remove_file(&temp);
        return Err(SAVE_ERROR.into());
    }
    Ok(())
}

const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: PCWSTR = w!("KakaoTalkAdBlock");
const REG_ERROR: &str = "자동 실행 등록 상태를 확인할 수 없습니다.";
const REG_CONFLICT: &str = "같은 이름의 다른 자동 실행 항목이 있어 변경하지 않았습니다.";
const REG_WRITE_ERROR: &str = "자동 실행 설정을 변경할 수 없습니다.";
const PATH_ERROR: &str = "자동 실행에 사용할 프로그램 경로를 확인할 수 없습니다.";
// The Run command is limited to 260 UTF-16 units, plus the REG_SZ terminator.
const MAX_COMMAND_BYTES: usize = (260 + 1) * 2;

fn command(path: &Path) -> Result<Vec<u8>, String> {
    let Some(path) = path
        .to_str()
        .filter(|p| path.is_absolute() && !p.contains(['"', '\0']))
    else {
        return Err(PATH_ERROR.into());
    };
    let bytes: Vec<_> = format!("\"{path}\" --tray\0")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    if bytes.len() > MAX_COMMAND_BYTES {
        return Err("프로그램 경로가 길어 자동 실행에 등록할 수 없습니다.".into());
    }
    Ok(bytes)
}

fn run_key(access: REG_SAM_FLAGS, create: bool) -> Result<Option<Owned<HKEY>>, String> {
    let mut key = HKEY::default();
    // SAFETY: Only the fixed HKCU subkey is opened. The output handle is live,
    // and no security descriptor or custom class is supplied.
    let status = unsafe {
        if create {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                access,
                None,
                &mut key,
                None,
            )
        } else {
            RegOpenKeyExW(HKEY_CURRENT_USER, RUN, None, access, &mut key)
        }
    };
    match status {
        // SAFETY: A non-empty subkey was opened successfully; Owned calls RegCloseKey.
        ERROR_SUCCESS => Ok(Some(unsafe { Owned::new(key) })),
        ERROR_FILE_NOT_FOUND if !create => Ok(None),
        _ => Err(REG_ERROR.into()),
    }
}

fn matches_value(kind: REG_VALUE_TYPE, data: &[u8], expected: &[u8]) -> Result<bool, String> {
    // Compare all bytes, including the terminator. Never expand environment
    // variables or treat a matching prefix as ownership of somebody else's entry.
    if kind != REG_SZ || data != expected {
        return Err(REG_CONFLICT.into());
    }
    Ok(true)
}

fn registered(key: HKEY, expected: &[u8]) -> Result<bool, String> {
    let mut kind = REG_VALUE_TYPE::default();
    let mut buf = [0u8; MAX_COMMAND_BYTES];
    let mut len = buf.len() as u32;
    // SAFETY: The key has KEY_QUERY_VALUE, len is in bytes, and all outputs
    // remain valid for the call. Read the buffer only on success.
    let status = unsafe {
        RegQueryValueExW(
            key,
            NAME,
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
    };
    match status {
        ERROR_FILE_NOT_FOUND => Ok(false),
        ERROR_SUCCESS => matches_value(kind, &buf[..len as usize], expected),
        ERROR_MORE_DATA => Err(REG_CONFLICT.into()),
        _ => Err(REG_ERROR.into()),
    }
}

/// Reports this executable's Run value. Windows may separately prevent startup.
pub(super) fn startup() -> Result<bool, String> {
    let Some(key) = run_key(KEY_QUERY_VALUE, false)? else {
        return Ok(false);
    };
    registered(
        *key,
        &command(&env::current_exe().map_err(|_| PATH_ERROR)?)?,
    )
}

pub(super) fn set_startup(enabled: bool) -> Result<(), String> {
    let expected = command(&env::current_exe().map_err(|_| PATH_ERROR)?)?;
    let Some(key) = run_key(KEY_QUERY_VALUE | KEY_SET_VALUE, enabled)? else {
        return Ok(());
    };
    if registered(*key, &expected)? == enabled {
        return Ok(());
    }
    // SAFETY: Only this program's fixed value is touched. The REG_SZ command
    // is NUL-terminated, and the handle and bytes outlive both calls.
    let status = unsafe {
        if enabled {
            RegSetValueExW(*key, NAME, None, REG_SZ, Some(&expected))
        } else {
            RegDeleteValueW(*key, NAME)
        }
    };
    if status != ERROR_SUCCESS || registered(*key, &expected)? != enabled {
        return Err(REG_WRITE_ERROR.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::REG_EXPAND_SZ;

    #[test]
    fn missing_settings_do_not_create_files_and_updates_replace_only_valid_settings() {
        let dir = env::temp_dir().join(format!("kta-settings-test-{}", process::id()));
        assert!(!dir.exists());
        assert!(!load_from(&dir).unwrap());
        assert!(!dir.exists());
        save_to(&dir, true).unwrap();
        assert!(load_from(&dir).unwrap());
        save_to(&dir, false).unwrap();
        assert!(!load_from(&dir).unwrap());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        let path = dir.join(FILE);
        for invalid in [
            "schema_version = 1\n[cosmetic]\nenabled = 1",
            "schema_version = 2\n[cosmetic]\nenabled = true",
            "schema_version = 1\n[cosmetic]\nenabled = true\nsomething = 42",
            "[broken",
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(load_from(&dir).is_err());
            assert!(save_to(&dir, true).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn startup_requires_our_exact_quoted_absolute_path_and_type() {
        let expected = command(Path::new(r"C:\한글 폴더\tray.exe")).unwrap();
        let raw: Vec<_> = "\"C:\\한글 폴더\\tray.exe\" --tray\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(matches_value(REG_SZ, &raw, &expected).unwrap());
        assert!(matches_value(REG_EXPAND_SZ, &raw, &expected).is_err());
        assert!(matches_value(REG_SZ, &raw[..raw.len() - 2], &expected).is_err());
        let other = command(Path::new(r"D:\other\tray.exe")).unwrap();
        assert!(matches_value(REG_SZ, &other, &expected).is_err());
        assert!(command(Path::new("tray.exe")).is_err());
        assert!(command(Path::new("C:\\bad\"name.exe")).is_err());
        assert!(command(Path::new(&format!("C:\\{}.exe", "x".repeat(260)))).is_err());
    }
}
