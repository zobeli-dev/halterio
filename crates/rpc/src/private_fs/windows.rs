//! Who may open the data folder on Windows (security audit 2026-12-05, R-17).
//!
//! `%LOCALAPPDATA%` is already the user's own, and a folder there inherits
//! that. A data folder somewhere else (`HALTERIO_DATA_DIR` on a second drive,
//! say) inherits whatever that place allows, which on a new drive is every
//! account of the computer. So the folder's access list is read at start, and
//! when it lets in anyone but the user, SYSTEM and the administrators, it is
//! replaced by those three, for everything inside too.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GetNamedSecurityInfoW, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, SET_ACCESS,
    SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    ACE_HEADER, ACL, CreateWellKnownSid, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
    GetTokenInformation, IsWellKnownSid, PROTECTED_DACL_SECURITY_INFORMATION, PSID,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT, TOKEN_QUERY, TOKEN_USER, TokenUser,
    WELL_KNOWN_SID_TYPE, WinBuiltinAdministratorsSid, WinCreatorOwnerRightsSid,
    WinCreatorOwnerSid, WinLocalSystemSid,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
/// A SID is at most 68 bytes; kept 8-aligned.
type SidBuffer = [u64; 9];

/// Make `dir` the user's own when it isn't. `Ok(true)`: it was changed.
pub(super) fn restrict_dir(dir: &Path) -> io::Result<bool> {
    let user = TokenUserSid::current()?;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    if !lets_others_in(&wide, &user)? {
        return Ok(false);
    }
    let system = well_known(WinLocalSystemSid)?;
    let administrators = well_known(WinBuiltinAdministratorsSid)?;
    let entry = |sid: PSID| EXPLICIT_ACCESS_W {
        grfAccessPermissions: FILE_ALL_ACCESS,
        grfAccessMode: SET_ACCESS,
        grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid.cast(),
        },
    };
    let entries = [
        entry(user.sid()),
        entry(system.as_ptr() as PSID),
        entry(administrators.as_ptr() as PSID),
    ];
    let mut acl: *mut ACL = null_mut();
    // SAFETY: `entries` and the SIDs they point at outlive the call; `acl` is
    // freed below.
    check(unsafe { SetEntriesInAclW(entries.len() as u32, entries.as_ptr(), null_mut(), &mut acl) })?;
    let acl = LocalPtr(acl.cast());
    // Protected: nothing is inherited from the folder above any more. Windows
    // passes the new entries on to what is inside.
    // SAFETY: `wide` is NUL-terminated and `acl` is a valid ACL.
    check(unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            acl.0.cast(),
            null_mut(),
        )
    })?;
    Ok(true)
}

/// Whether the folder's access list allows an account other than the user,
/// SYSTEM and the administrators.
fn lets_others_in(wide: &[u16], user: &TokenUserSid) -> io::Result<bool> {
    let mut dacl: *mut ACL = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: `wide` is NUL-terminated; `dacl` points into `descriptor`,
    // which lives until the end of this function.
    check(unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut descriptor,
        )
    })?;
    let _descriptor = LocalPtr(descriptor);
    // No list at all allows everyone.
    if dacl.is_null() {
        return Ok(true);
    }
    // SAFETY: a valid ACL Windows just returned.
    let count = unsafe { (*dacl).AceCount };
    for index in 0..u32::from(count) {
        let mut ace = null_mut();
        // SAFETY: `index` is below the ACL's own count.
        if unsafe { GetAce(dacl, index, &mut ace) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: every ACE starts with a header.
        let kind = unsafe { (*ace.cast::<ACE_HEADER>()).AceType };
        // ACCESS_ALLOWED_ACE and its callback form: header, mask, SID. The
        // object forms aren't used on files; entries that deny let no one in.
        const ALLOWED: u8 = 0;
        const ALLOWED_CALLBACK: u8 = 9;
        if kind != ALLOWED && kind != ALLOWED_CALLBACK {
            continue;
        }
        // SAFETY: the SID follows the 4-byte header and the 4-byte mask.
        let sid: PSID = unsafe { ace.cast::<u8>().add(8) }.cast();
        if !is_own(sid, user) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_own(sid: PSID, user: &TokenUserSid) -> bool {
    // SAFETY: `sid` is a valid SID inside an ACE Windows returned. Its
    // authority is the six bytes after the revision and the count.
    let authority = unsafe { std::slice::from_raw_parts(sid.cast::<u8>().add(2), 6) };
    // S-1-15-…: an app sandbox of an account that is let in anyway.
    authority == [0, 0, 0, 0, 0, 15]
        || unsafe { EqualSid(sid, user.sid()) } != 0
        || [
            WinLocalSystemSid,
            WinBuiltinAdministratorsSid,
            WinCreatorOwnerSid,
            WinCreatorOwnerRightsSid,
        ]
        .into_iter()
        .any(|known| unsafe { IsWellKnownSid(sid, known) } != 0)
}

fn well_known(kind: WELL_KNOWN_SID_TYPE) -> io::Result<SidBuffer> {
    let mut sid: SidBuffer = [0; 9];
    let mut size = size_of_val(&sid) as u32;
    // SAFETY: the buffer holds any SID, and `size` says how large it is.
    if unsafe { CreateWellKnownSid(kind, null_mut(), sid.as_mut_ptr().cast(), &mut size) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(sid)
}

/// The account this process runs as.
struct TokenUserSid(Vec<u64>);

impl TokenUserSid {
    fn current() -> io::Result<TokenUserSid> {
        let mut token: HANDLE = null_mut();
        // SAFETY: `token` is closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // TOKEN_USER and the SID it points at.
        let mut buffer = vec![0u64; 32];
        let mut size = 0;
        // SAFETY: the buffer is 8-aligned and its size is passed.
        let read = unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * size_of::<u64>()) as u32,
                &mut size,
            )
        };
        let error = io::Error::last_os_error();
        unsafe { CloseHandle(token) };
        if read == 0 {
            return Err(error);
        }
        Ok(TokenUserSid(buffer))
    }

    fn sid(&self) -> PSID {
        // SAFETY: `current` filled the buffer with a TOKEN_USER, whose SID is
        // in the same buffer.
        unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
}

/// Memory Windows allocated for us.
struct LocalPtr(*mut core::ffi::c_void);

impl Drop for LocalPtr {
    fn drop(&mut self) {
        // SAFETY: allocated by the API that returned it, freed once.
        unsafe { LocalFree(self.0) };
    }
}

fn check(status: u32) -> io::Result<()> {
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icacls(args: &[&std::ffi::OsStr]) -> String {
        let system = std::env::var("SystemRoot").unwrap();
        let out = std::process::Command::new(format!("{system}\\System32\\icacls.exe"))
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn lets_others(path: &Path) -> bool {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        lets_others_in(&wide, &TokenUserSid::current().unwrap()).unwrap()
    }

    #[test]
    fn a_folder_others_can_open_becomes_the_users_own_with_everything_in_it() {
        let root = tempfile::tempdir().unwrap();
        // What a new drive gives every folder on it: Authenticated Users,
        // here on the folder above.
        let shared = root.path().join("shared");
        std::fs::create_dir(&shared).unwrap();
        icacls(&[
            shared.as_os_str(),
            "/grant".as_ref(),
            "*S-1-5-11:(OI)(CI)M".as_ref(),
        ]);
        let data = shared.join("Halterio data");
        std::fs::create_dir(&data).unwrap();
        std::fs::write(data.join("session.json"), "secret").unwrap();
        assert!(lets_others(&data) && lets_others(&data.join("session.json")));

        assert!(restrict_dir(&data).unwrap());
        assert!(!lets_others(&data));
        assert!(!lets_others(&data.join("session.json")), "what was in it too");
        std::fs::write(data.join("identity.key"), "later").unwrap();
        assert!(!lets_others(&data.join("identity.key")), "and what comes later");
        // The user still has it, and a second start changes nothing.
        assert_eq!(std::fs::read(data.join("session.json")).unwrap(), b"secret");
        assert!(!restrict_dir(&data).unwrap());
        assert!(lets_others(&shared), "only the data folder");
    }

    #[test]
    fn a_folder_that_is_the_users_own_stays_as_it_is() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("own");
        std::fs::create_dir(&data).unwrap();
        // As in `%LOCALAPPDATA%`: the user, SYSTEM and the administrators.
        restrict_dir(&data).unwrap();
        let child = data.join("child");
        std::fs::create_dir(&child).unwrap();
        let before = icacls(&[child.as_os_str()]);
        assert!(!restrict_dir(&child).unwrap());
        assert_eq!(icacls(&[child.as_os_str()]), before);
    }
}
