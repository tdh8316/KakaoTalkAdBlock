//! Identify the executable separately from the window layout.

use std::{
    fs::OpenOptions,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
};

use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ,
};

use super::{
    Image, ImageCheck, ProcessInfo, image_name, local_file, product_version, publisher,
    standard_directory,
};

fn eligible(info: ProcessInfo, path: &str) -> bool {
    info.image == Image::KakaoTalk
        && info.standard_path
        && info.version.is_some_and(|v| v != [0; 4])
        && path.rsplit_once('\\').is_some_and(|(directory, name)| {
            standard_directory(directory) && image_name(name) == Some(info.image)
        })
}

pub(super) fn verify(info: ProcessInfo, path: &str) -> ImageCheck {
    if !eligible(info, path) || !local_file(path) {
        return ImageCheck::Rejected;
    }
    // Reject the last component if it became a link. Deny writes and replacement
    // only during this check, so the session does not hold up client updates.
    let Ok(file) = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)
    else {
        return ImageCheck::Rejected;
    };
    let Ok(metadata) = file.metadata() else {
        return ImageCheck::Rejected;
    };
    let forbidden = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_OFFLINE;
    if !metadata.is_file() || metadata.file_attributes() & forbidden.0 != 0 {
        return ImageCheck::Rejected;
    }
    verify_identity(info.version, product_version(path), || {
        publisher::trusted_kakao(path, &file)
    })
}

// Compare two observations of this instance, never a list of supported versions.
fn verify_identity(
    discovered: Option<[u16; 4]>,
    current: Option<[u16; 4]>,
    signed_by_kakao: impl FnOnce() -> bool,
) -> ImageCheck {
    match current {
        Some(version) if discovered == Some(version) && version != [0; 4] && signed_by_kakao() => {
            ImageCheck::Signed(version)
        }
        _ => ImageCheck::Rejected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cosmetic::discovery::ProcessKey;

    #[test]
    fn only_main_client_in_a_standard_directory_can_be_checked() {
        let path = r"X:\Program Files\Kakao\KakaoTalk\KakaoTalk.exe";
        let mut info = ProcessInfo {
            key: ProcessKey { pid: 7, created: 8 },
            image: Image::KakaoTalk,
            version: Some([1, 2, 3, 4]),
            standard_path: true,
        };
        assert!(eligible(info, path));
        assert!(eligible(info, &path.to_ascii_lowercase()));
        for other in [
            r"X:\Temp\Kakao\KakaoTalk\KakaoTalk.exe",
            r"X:\Program Files\Kakao\KakaoTalk\Other.exe",
            r"\\remote\Kakao\KakaoTalk\KakaoTalk.exe",
            r"X:\Program Files\Kakao\KakaoTalk\KakaoTalkUI.exe",
        ] {
            assert!(!eligible(info, other));
        }
        info.version = Some([1, 2, 3, 5]);
        assert!(eligible(info, path));
        info.version = None;
        assert!(!eligible(info, path));
        info.version = Some([1, 2, 3, 4]);
        info.image = Image::KakaoTalkUi;
        assert!(!eligible(info, path));
    }

    #[test]
    fn every_version_requires_a_valid_kakao_signature() {
        for version in [[1, 2, 3, 4], [1, 2, 3, 5], [9, 0, 0, 0]] {
            let check = |signed| verify_identity(Some(version), Some(version), || signed);
            assert_eq!(check(true), ImageCheck::Signed(version));
            assert_eq!(check(false), ImageCheck::Rejected);
        }
    }

    #[test]
    fn missing_or_changed_versions_fail_before_signature_verification() {
        let version = Some([1, 2, 3, 4]);
        for (first, second) in [
            (None, None),
            (None, version),
            (version, None),
            (Some([0; 4]), Some([0; 4])),
            (version, Some([1, 2, 3, 5])),
        ] {
            assert_eq!(
                verify_identity(first, second, || panic!()),
                ImageCheck::Rejected
            );
        }
    }
}
