//! Who signed a downloaded program file, so a change of signer can be caught (ReShade's DLLs).
use anyhow::{bail, Result};
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct Signer {
    pub name: String,
    /// SHA-256 of the signing certificate, in hex.
    pub thumbprint: String,
    /// The chain ends at a root Windows trusts.
    pub trusted: bool,
}

/// The file's signer. Fails without a signature, or if the file changed after it was signed.
/// The certificate needn't chain to a root Windows trusts (ReShade's own doesn't).
#[cfg(windows)]
pub fn of(path: &Path) -> Result<Signer> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Security::Cryptography::*;
    use windows_sys::Win32::Security::WinTrust::*;

    // Signature checks that only fail on whom the chain ends at.
    const UNTRUSTED_ROOT: i32 = 0x800B0109u32 as i32;
    const CHAINING: i32 = 0x800B010Au32 as i32;
    const EXPIRED: i32 = 0x800B0101u32 as i32;
    const NO_SIGNATURE: i32 = 0x800B0100u32 as i32;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut file = WINTRUST_FILE_INFO { cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32, pcwszFilePath: wide.as_ptr(), ..Default::default() };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let hwnd = -1isize as windows_sys::Win32::Foundation::HWND;
    let r = unsafe { WinVerifyTrust(hwnd, &mut action, &mut data as *mut _ as *mut _) };
    let signer = (r == 0 || r == UNTRUSTED_ROOT || r == CHAINING || r == EXPIRED).then(|| unsafe {
        let prov = WTHelperProvDataFromStateData(data.hWVTStateData);
        let sgnr = if prov.is_null() { std::ptr::null_mut() } else { WTHelperGetProvSignerFromChain(prov, 0, 0, 0) };
        let cert = if sgnr.is_null() { std::ptr::null_mut() } else { WTHelperGetProvCertFromChain(sgnr, 0) };
        if cert.is_null() || (*cert).pCert.is_null() {
            return None;
        }
        let c = (*cert).pCert;
        let mut name = [0u16; 256];
        let n = CertGetNameStringW(c, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, std::ptr::null(), name.as_mut_ptr(), name.len() as u32);
        let mut hash = [0u8; 32];
        let mut len = hash.len() as u32;
        let ok = CertGetCertificateContextProperty(c, CERT_SHA256_HASH_PROP_ID, hash.as_mut_ptr().cast(), &mut len) != 0;
        ok.then(|| Signer {
            name: String::from_utf16_lossy(&name[..(n as usize).saturating_sub(1)]),
            thumbprint: hash[..len as usize].iter().map(|b| format!("{b:02x}")).collect(),
            trusted: r == 0,
        })
    });
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe { WinVerifyTrust(hwnd, &mut action, &mut data as *mut _ as *mut _) };
    match signer.flatten() {
        Some(s) => Ok(s),
        None if r == NO_SIGNATURE => bail!("{} isn't signed", path.display()),
        None => bail!("{}'s signature doesn't check out (0x{:08x})", path.display(), r as u32),
    }
}

#[cfg(not(windows))]
pub fn of(path: &Path) -> Result<Signer> {
    bail!("can't check {}'s signature here", path.display())
}

/// Ok when `now` is the pinned signer, or nothing was pinned yet.
pub fn same(pinned: Option<&str>, now: &Signer, what: &str) -> Result<()> {
    match pinned.map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) if !p.eq_ignore_ascii_case(&now.thumbprint) => {
            bail!(
                "{what} is signed with a different certificate than before (now \"{}\"), so it wasn't installed.                  If ReShade really changed its certificate, delete reshade.signer in Gamut's data folder and try again",
                now.name
            )
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsigned_files_are_refused() {
        let p = std::env::temp_dir().join(format!("gamut-unsigned-{}.dll", std::process::id()));
        std::fs::write(&p, b"MZ not really a program").unwrap();
        assert!(of(&p).is_err());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn a_new_signer_is_refused() {
        let s = Signer { name: "ReShade".into(), thumbprint: "ab12".into(), trusted: false };
        assert!(same(None, &s, "x").is_ok());
        assert!(same(Some(""), &s, "x").is_ok());
        assert!(same(Some("AB12\n"), &s, "x").is_ok());
        let e = same(Some("cd34"), &s, "ReShade").unwrap_err().to_string();
        assert!(e.contains("different certificate") && e.contains("ReShade"), "{e}");
    }

    /// `GAMUT_SIGNED=<file> cargo test -p gamut-core --lib -- --ignored signer_of_file --nocapture`
    #[test]
    #[ignore]
    fn signer_of_file() {
        let p = std::env::var("GAMUT_SIGNED").unwrap();
        println!("{:?}", of(Path::new(&p)));
        // A changed byte breaks the signature.
        let copy = std::env::temp_dir().join(format!("gamut-signed-{}.dll", std::process::id()));
        let mut b = std::fs::read(&p).unwrap();
        let mid = b.len() / 2;
        b[mid] ^= 0xff;
        std::fs::write(&copy, b).unwrap();
        let tampered = of(&copy);
        println!("tampered: {tampered:?}");
        let _ = std::fs::remove_file(&copy);
        assert!(tampered.is_err());
    }
}
