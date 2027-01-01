//! Minimal, audited Win32 Credential Manager wrapper (`CredReadW`/`CredWriteW`/`CredDeleteW`)
//! using Microsoft's official `windows-sys` bindings, isolating FFI outside `knowledgeos-backend`
//! so `knowledgeos-backend` retains `#![forbid(unsafe_code)]`.

use zeroize::Zeroizing;

const MAX_TARGET_CHARS: usize = 512;

/// Platform-neutral error classification without exposing secret bytes or raw Win32 strings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WinCredError {
    NotFound,
    AccessDenied,
    InvalidLocator,
    InvalidSecretLength,
    PlatformFailure,
    UnsupportedPlatform,
}

fn format_target_name(service: &str, account: &str) -> Result<String, WinCredError> {
    if service.is_empty() || account.is_empty() || service.contains('\0') || account.contains('\0')
    {
        return Err(WinCredError::InvalidLocator);
    }
    let target = format!("{account}.{service}");
    if target.encode_utf16().count() > MAX_TARGET_CHARS {
        return Err(WinCredError::InvalidLocator);
    }
    Ok(target)
}

#[cfg(target_os = "windows")]
mod imp {
    use core::ptr;

    use windows_sys::Win32::{
        Foundation::{
            ERROR_ACCESS_DENIED, ERROR_BAD_USERNAME, ERROR_INVALID_PARAMETER,
            ERROR_NO_SUCH_LOGON_SESSION, ERROR_NOT_FOUND, GetLastError, WIN32_ERROR,
        },
        Security::Credentials::{
            CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
            CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
        },
    };
    use zeroize::Zeroizing;

    use super::{WinCredError, format_target_name};

    struct CredGuard(*mut CREDENTIALW);

    impl Drop for CredGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` was allocated by `CredReadW` and has not been freed yet.
                unsafe {
                    CredFree(self.0.cast());
                }
            }
        }
    }

    fn to_wide_null(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(core::iter::once(0)).collect()
    }

    pub(super) const fn map_win32_error(code: WIN32_ERROR) -> WinCredError {
        match code {
            ERROR_NOT_FOUND => WinCredError::NotFound,
            ERROR_ACCESS_DENIED | ERROR_NO_SUCH_LOGON_SESSION => WinCredError::AccessDenied,
            ERROR_INVALID_PARAMETER | ERROR_BAD_USERNAME => WinCredError::InvalidLocator,
            _ => WinCredError::PlatformFailure,
        }
    }

    pub(super) fn read_secret(
        service: &str,
        account: &str,
    ) -> Result<Zeroizing<Vec<u8>>, WinCredError> {
        let target = format_target_name(service, account)?;
        let target_wide = to_wide_null(&target);
        let mut raw_cred: *mut CREDENTIALW = ptr::null_mut();

        // SAFETY: `target_wide` is NUL-terminated UTF-16 and `raw_cred` is a valid out-pointer.
        let ok = unsafe {
            CredReadW(
                target_wide.as_ptr(),
                CRED_TYPE_GENERIC,
                0,
                &raw mut raw_cred,
            )
        };
        if ok == 0 {
            // SAFETY: `GetLastError` reads the calling thread's Win32 last-error code.
            return Err(map_win32_error(unsafe { GetLastError() }));
        }
        let guard = CredGuard(raw_cred);
        if guard.0.is_null() {
            return Err(WinCredError::PlatformFailure);
        }

        // SAFETY: `CredReadW` succeeded and populated a valid `CREDENTIALW` until `guard` drops.
        let cred = unsafe { &*guard.0 };
        let len =
            usize::try_from(cred.CredentialBlobSize).map_err(|_| WinCredError::PlatformFailure)?;
        if len == 0 || cred.CredentialBlob.is_null() {
            return Ok(Zeroizing::new(Vec::new()));
        }
        // SAFETY: `CredentialBlob` is valid for `CredentialBlobSize` bytes per Win32 contract.
        let slice = unsafe { core::slice::from_raw_parts(cred.CredentialBlob, len) };
        Ok(Zeroizing::new(slice.to_vec()))
    }

    pub(super) fn write_secret(
        service: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), WinCredError> {
        let blob_size =
            u32::try_from(secret.len()).map_err(|_| WinCredError::InvalidSecretLength)?;
        if blob_size > CRED_MAX_CREDENTIAL_BLOB_SIZE {
            return Err(WinCredError::InvalidSecretLength);
        }
        let target = format_target_name(service, account)?;
        let mut target_wide = to_wide_null(&target);
        let mut account_wide = to_wide_null(account);
        let mut blob = Zeroizing::new(secret.to_vec());

        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: target_wide.as_mut_ptr(),
            Comment: ptr::null_mut(),
            LastWritten: windows_sys::Win32::Foundation::FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            },
            CredentialBlobSize: blob_size,
            CredentialBlob: if blob.is_empty() {
                ptr::null_mut()
            } else {
                blob.as_mut_ptr()
            },
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: ptr::null_mut(),
            TargetAlias: ptr::null_mut(),
            UserName: account_wide.as_mut_ptr(),
        };

        // SAFETY: All pointers in `cred` point to live buffers for the duration of `CredWriteW`.
        let ok = unsafe { CredWriteW(&raw const cred, 0) };
        if ok == 0 {
            // SAFETY: `GetLastError` reads the calling thread's Win32 last-error code.
            return Err(map_win32_error(unsafe { GetLastError() }));
        }
        Ok(())
    }

    pub(super) fn delete_secret(service: &str, account: &str) -> Result<(), WinCredError> {
        let target = format_target_name(service, account)?;
        let target_wide = to_wide_null(&target);

        // SAFETY: `target_wide` is NUL-terminated UTF-16.
        let ok = unsafe { CredDeleteW(target_wide.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            // SAFETY: `GetLastError` reads the calling thread's Win32 last-error code.
            return Err(map_win32_error(unsafe { GetLastError() }));
        }
        Ok(())
    }
}

/// Reads a generic credential secret from Windows Credential Manager.
///
/// # Errors
///
/// Returns [`WinCredError`] when the target is invalid, missing, denied, or unsupported.
pub fn read_secret(service: &str, account: &str) -> Result<Zeroizing<Vec<u8>>, WinCredError> {
    #[cfg(target_os = "windows")]
    {
        imp::read_secret(service, account)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = format_target_name(service, account)?;
        Err(WinCredError::UnsupportedPlatform)
    }
}

/// Writes or replaces a generic credential secret in Windows Credential Manager.
///
/// # Errors
///
/// Returns [`WinCredError`] when the target/secret is invalid, denied, or unsupported.
pub fn write_secret(service: &str, account: &str, secret: &[u8]) -> Result<(), WinCredError> {
    #[cfg(target_os = "windows")]
    {
        imp::write_secret(service, account, secret)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (format_target_name(service, account)?, secret);
        Err(WinCredError::UnsupportedPlatform)
    }
}

/// Deletes a generic credential from Windows Credential Manager.
///
/// # Errors
///
/// Returns [`WinCredError`] when the target is invalid, missing, denied, or unsupported.
pub fn delete_secret(service: &str, account: &str) -> Result<(), WinCredError> {
    #[cfg(target_os = "windows")]
    {
        imp::delete_secret(service, account)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = format_target_name(service, account)?;
        Err(WinCredError::UnsupportedPlatform)
    }
}

#[cfg(test)]
mod tests {
    use super::{WinCredError, format_target_name};

    #[test]
    fn target_name_validates_components_and_bounds() {
        assert_eq!(
            format_target_name("io.knowledgeos.secure-vault", "v1:k1"),
            Ok("v1:k1.io.knowledgeos.secure-vault".to_owned())
        );
        assert_eq!(
            format_target_name("", "account"),
            Err(WinCredError::InvalidLocator)
        );
        assert_eq!(
            format_target_name("service", "bad\0account"),
            Err(WinCredError::InvalidLocator)
        );
        assert_eq!(
            format_target_name("service", &"a".repeat(520)),
            Err(WinCredError::InvalidLocator)
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn maps_win32_error_codes_without_leaking_details() {
        use windows_sys::Win32::Foundation::{
            ERROR_ACCESS_DENIED, ERROR_BAD_USERNAME, ERROR_INVALID_PARAMETER,
            ERROR_NO_SUCH_LOGON_SESSION, ERROR_NOT_FOUND,
        };

        assert_eq!(
            super::imp::map_win32_error(ERROR_NOT_FOUND),
            WinCredError::NotFound
        );
        assert_eq!(
            super::imp::map_win32_error(ERROR_ACCESS_DENIED),
            WinCredError::AccessDenied
        );
        assert_eq!(
            super::imp::map_win32_error(ERROR_NO_SUCH_LOGON_SESSION),
            WinCredError::AccessDenied
        );
        assert_eq!(
            super::imp::map_win32_error(ERROR_INVALID_PARAMETER),
            WinCredError::InvalidLocator
        );
        assert_eq!(
            super::imp::map_win32_error(ERROR_BAD_USERNAME),
            WinCredError::InvalidLocator
        );
    }
}
