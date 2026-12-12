//! Session scoped leases, released by Windows even after an abnormal exit.
use windows::{
    Win32::{
        Foundation::{E_FAIL, ERROR_ALREADY_EXISTS, GetLastError, HANDLE},
        System::Threading::CreateMutexW,
    },
    core::{Error, Owned, PCWSTR, Result, w},
};

pub(super) type Lease = Owned<HANDLE>;

fn claim(name: PCWSTR) -> Result<Option<Lease>> {
    // SAFETY: Static NUL-terminated names. No mutex ownership is requested:
    // the lifetime of the non-inheritable handle is the only signal.
    unsafe {
        let handle = Owned::new(CreateMutexW(None, false, name)?);
        Ok((GetLastError() != ERROR_ALREADY_EXISTS).then_some(handle))
    }
}

pub(super) fn gui() -> Result<Option<Lease>> {
    claim(w!("Local\\KakaoTalkAdBlock.GUI.v1"))
}

pub(super) fn filter() -> Result<Lease> {
    #[cfg(not(test))]
    let name = w!("Local\\KakaoTalkAdBlock.Filter.v1");
    #[cfg(test)]
    let name = w!("Local\\KakaoTalkAdBlock.TestHook.v1");
    claim(name)?.ok_or_else(|| Error::new(E_FAIL, "이미 광고 차단을 실행하고 있습니다."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lease_is_exclusive_until_last_handle_closes() -> Result<()> {
        let name = w!("Local\\KakaoTalkAdBlock.TestLease.v1");
        let first = claim(name)?.unwrap();
        assert!(claim(name)?.is_none());
        drop(first);
        assert!(claim(name)?.is_some());
        Ok(())
    }
}
