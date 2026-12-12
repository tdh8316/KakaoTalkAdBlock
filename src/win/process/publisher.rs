//! Offline Authenticode verification for an already opened local client image.

use std::{fs::File, mem::size_of, os::windows::io::AsRawHandle};

use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, INVALID_HANDLE_VALUE},
        Security::{
            Cryptography::{CERT_NAME_ATTR_TYPE, CertGetNameStringW, szOID_ORGANIZATION_NAME},
            WinTrust::{
                WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0,
                WINTRUST_FILE_INFO, WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE,
                WTD_DISABLE_MD2_MD4, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
                WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvCertFromChain,
                WTHelperGetProvSignerFromChain, WTHelperProvDataFromStateData, WinVerifyTrust,
            },
        },
    },
    core::{GUID, HSTRING, PCWSTR},
};

const ORGANIZATION: &str = "Kakao Corp.";

fn expected_subject(name: &[u16]) -> bool {
    name.iter()
        .copied()
        .eq(ORGANIZATION.encode_utf16().chain([0]))
}

/// The caller supplies the handle it opened without write/delete sharing and
/// the same local path it validated. Neither may go away until CLOSE returns.
pub(super) fn trusted_kakao(path: &str, file: &File) -> bool {
    if path.contains('\0')
        || !matches!(
            path.as_bytes(),
            [b'A'..=b'Z' | b'a'..=b'z', b':', b'\\', ..]
        )
        || !super::local_file(path)
    {
        return false;
    }
    let path = HSTRING::from(path);
    let mut subject = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(path.as_ptr()),
        hFile: HANDLE(file.as_raw_handle()),
        ..Default::default()
    };

    struct Verification {
        action: GUID,
        data: WINTRUST_DATA,
    }
    impl Drop for Verification {
        fn drop(&mut self) {
            self.data.dwStateAction = WTD_STATEACTION_CLOSE;
            // SAFETY: Every VERIFY requires CLOSE, including a failed VERIFY.
            // All inputs and the borrowed file outlive this local guard.
            unsafe {
                WinVerifyTrust(
                    HWND(INVALID_HANDLE_VALUE.0),
                    &mut self.action,
                    (&raw mut self.data).cast(),
                );
            }
        }
    }

    let mut state = Verification {
        action: WINTRUST_ACTION_GENERIC_VERIFY_V2,
        data: WINTRUST_DATA {
            cbStruct: size_of::<WINTRUST_DATA>() as u32,
            dwUIChoice: WTD_UI_NONE,
            fdwRevocationChecks: WTD_REVOKE_NONE,
            dwUnionChoice: WTD_CHOICE_FILE,
            Anonymous: WINTRUST_DATA_0 {
                pFile: &raw mut subject,
            },
            dwStateAction: WTD_STATEACTION_VERIFY,
            dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_DISABLE_MD2_MD4,
            ..Default::default()
        },
    };
    // SAFETY: The union matches WTD_CHOICE_FILE. All provider pointers below
    // are borrowed only through the live verification state, never freed here.
    unsafe {
        let status = WinVerifyTrust(
            HWND(INVALID_HANDLE_VALUE.0),
            &mut state.action,
            (&raw mut state.data).cast(),
        );
        // The return type is LONG. Only zero indicates a trusted signature.
        if status != 0 || state.data.hWVTStateData.is_invalid() {
            return false;
        }
        let provider = WTHelperProvDataFromStateData(state.data.hWVTStateData);
        if provider.is_null() || (*provider).csSigners != 1 {
            return false;
        }
        // Inspect the verified primary signer, never a timestamp countersigner.
        let signer = WTHelperGetProvSignerFromChain(provider, 0, false, 0);
        if signer.is_null() || (*signer).dwError != 0 || (*signer).csCertChain == 0 {
            return false;
        }
        let Some(leaf) = WTHelperGetProvCertFromChain(signer, 0).as_ref() else {
            return false;
        };
        if leaf.pCert.is_null()
            || leaf.dwError != 0
            || leaf.fSelfSigned.as_bool()
            || leaf.fTestCert.as_bool()
        {
            return false;
        }
        // CERT_NAME_ATTR_TYPE selects the subject's organization by OID.
        // Reserve an extra unit so a truncated longer name cannot match.
        let mut name = [0u16; ORGANIZATION.len() + 2];
        let len = CertGetNameStringW(
            leaf.pCert,
            CERT_NAME_ATTR_TYPE,
            0,
            Some(szOID_ORGANIZATION_NAME.as_ptr().cast()),
            Some(&mut name),
        );
        name.get(..len as usize).is_some_and(expected_subject)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn organization_must_match_in_full_including_the_terminator() {
        let matches = |text: &str| expected_subject(&text.encode_utf16().collect::<Vec<_>>());
        assert!(matches("Kakao Corp.\0"));
        for name in [
            "",
            "\0",
            "Kakao Corp.",
            "Kakao Corp\0",
            "Kakao Corp. Ltd\0",
            "Kakao Corp.\0other\0",
            "Other Kakao Corp.\0",
        ] {
            assert!(!matches(name));
        }
    }

    #[test]
    fn our_test_binary_is_not_a_trusted_client() {
        let path = std::env::current_exe().unwrap();
        let file = File::open(&path).unwrap();
        assert!(!trusted_kakao(path.to_str().unwrap(), &file));
        assert!(!trusted_kakao("relative.exe", &file));
        assert!(!trusted_kakao("invalid\0path", &file));
    }
}
