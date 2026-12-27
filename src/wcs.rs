//! Install and associate an ICC file through WCS, and read back what is associated.
//!
//! The tray process only spawns this as a short-lived child. The calls that leak
//! handles (`WcsGetUsePerUserProfiles`, `WcsGetDefaultColorProfile`) die with it.
//! The original file is never rewritten.

use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, GetLastError};
use windows_sys::Win32::UI::ColorSystem::{
    CPST_NONE, CPT_ICC, GetColorDirectoryW, WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER,
    WCS_PROFILE_MANAGEMENT_SCOPE_SYSTEM_WIDE, WcsGetDefaultColorProfile,
    WcsGetDefaultColorProfileSize, WcsGetUsePerUserProfiles,
};

use crate::icc::{ProfileInfo, load_profile};

/// `CLASS_MONITOR` (`'mntr'`), packed the way MSVC packs a multi-character constant.
const CLASS_MONITOR: u32 = 0x6d6e_7472;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Association {
    Same { path: String },
    Other { path: String },
    None,
    Failed(String),
}

impl Association {
    pub fn label(&self) -> String {
        match self {
            Self::Same { .. } => "Windows is using this profile".to_string(),
            Self::Other { path } => {
                format!("Windows is using a different profile: {}", file_label(path))
            }
            Self::None => "No profile is assigned.".to_string(),
            Self::Failed(message) => message.clone(),
        }
    }

    pub fn bad(&self) -> bool {
        matches!(self, Self::Other { .. } | Self::Failed(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultProfile {
    Path(String),
    None,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    Association(Association),
    Default(DefaultProfile),
    InstallFailed(String),
    AssociateFailed(String),
    FailedArgs,
}

impl Report {
    pub fn text(&self) -> String {
        match self {
            Self::Association(association) => association.label(),
            Self::Default(DefaultProfile::Path(path)) => path.clone(),
            Self::Default(DefaultProfile::None) => "No profile is assigned.".to_string(),
            Self::Default(DefaultProfile::Failed(message)) => message.clone(),
            Self::InstallFailed(message) | Self::AssociateFailed(message) => message.clone(),
            Self::FailedArgs => "missing device key or profile path".to_string(),
        }
    }

    pub fn bad(&self) -> bool {
        match self {
            Self::Association(association) => association.bad(),
            Self::Default(DefaultProfile::Failed(_)) => true,
            Self::Default(DefaultProfile::Path(_) | DefaultProfile::None) => false,
            Self::InstallFailed(_) | Self::AssociateFailed(_) | Self::FailedArgs => true,
        }
    }
}

/// Resolved path of the profile Windows currently uses for one device.
pub fn default_profile(device_key: &str) -> DefaultProfile {
    if device_key.is_empty() {
        return DefaultProfile::Failed("missing device key".to_string());
    }
    match default_name(device_key) {
        Ok(Some(name)) => {
            let resolved = resolve_installed(&name);
            if resolved.is_file() {
                DefaultProfile::Path(resolved.display().to_string())
            } else {
                DefaultProfile::Failed(format!("assigned profile {name} cannot be found"))
            }
        }
        Ok(None) => DefaultProfile::None,
        Err(code) => DefaultProfile::Failed(format!("assigned profile query failed ({code})")),
    }
}

/// Read the default profile for one device and compare its profile ID and size.
pub fn query(device_key: &str, profile: &Path) -> Association {
    if device_key.is_empty() {
        return Association::Failed("missing device key".to_string());
    }
    match default_name(device_key) {
        Ok(Some(name)) => identify(profile, &name),
        Ok(None) => Association::None,
        Err(code) => Association::Failed(format!("assigned profile query failed ({code})")),
    }
}

/// Install the original file and make it the default for one device.
pub fn assign(device_key: &str, profile: &Path) -> Report {
    if device_key.is_empty() {
        return Report::AssociateFailed("missing device key".to_string());
    }
    if !profile.is_file() {
        return Report::InstallFailed("profile file does not exist".to_string());
    }
    let Some(file_name) = profile.file_name().and_then(|name| name.to_str()) else {
        return Report::InstallFailed("profile file name cannot be used".to_string());
    };
    let (key, scope) = match open_scope(device_key) {
        Ok(opened) => opened,
        Err(code) => {
            return Report::AssociateFailed(format!("cannot read the profile scope ({code})"));
        }
    };
    if let Err(code) = install_profile(profile) {
        return Report::InstallFailed(format!("Profile install failed ({code})"));
    }
    if let Err(code) = associate(&key, scope, file_name) {
        return Report::AssociateFailed(format!("Profile assignment failed ({code})"));
    }
    if !is_default(&key, scope, file_name) {
        let _ = disassociate(&key, scope, file_name);
        if let Err(code) = associate(&key, scope, file_name) {
            return Report::AssociateFailed(format!("Profile assignment failed ({code})"));
        }
    }
    Report::Association(query(&key, profile))
}

/// Handle `--wcs-query`, `--wcs-assign` and `--wcs-default`. Any other arguments belong to the tray.
pub fn cli(args: &[String]) -> Option<i32> {
    let command = args.first().map(String::as_str)?;
    let report = match command {
        "--wcs-query" => match two_args(args) {
            Some((key, path)) => Report::Association(query(&key, Path::new(&path))),
            None => Report::FailedArgs,
        },
        "--wcs-assign" => match two_args(args) {
            Some((key, path)) => assign(&key, Path::new(&path)),
            None => Report::FailedArgs,
        },
        "--wcs-default" => match args.get(1) {
            Some(key) if !key.is_empty() => Report::Default(default_profile(key)),
            _ => Report::FailedArgs,
        },
        _ => return None,
    };
    print_report(&report);
    Some(0)
}

pub fn parse_report(text: &str) -> Result<Report, String> {
    let line = text
        .lines()
        .find(|line| line.starts_with("huerig-wcs\t"))
        .ok_or("the short process returned no result")?;
    let mut parts = line.splitn(4, '\t');
    let _marker = parts.next();
    let _version = parts.next();
    let kind = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("").to_string();
    match kind {
        "same" => Ok(Report::Association(Association::Same { path: rest })),
        "other" => Ok(Report::Association(Association::Other { path: rest })),
        "none" => Ok(Report::Association(Association::None)),
        "default" => Ok(Report::Default(DefaultProfile::Path(rest))),
        "default-none" => Ok(Report::Default(DefaultProfile::None)),
        "default-failed" => Ok(Report::Default(DefaultProfile::Failed(rest))),
        "failed" => Ok(Report::Association(Association::Failed(rest))),
        "install-failed" => Ok(Report::InstallFailed(rest)),
        "associate-failed" => Ok(Report::AssociateFailed(rest)),
        _ => Err(format!("unknown process reply: {line}")),
    }
}

fn two_args(args: &[String]) -> Option<(String, String)> {
    if args.len() < 3 {
        None
    } else {
        Some((args[1].clone(), args[2].clone()))
    }
}

fn print_report(report: &Report) {
    let line = match report {
        Report::Association(Association::Same { path }) => format!("huerig-wcs\t1\tsame\t{path}"),
        Report::Association(Association::Other { path }) => {
            format!("huerig-wcs\t1\tother\t{path}")
        }
        Report::Association(Association::None) => "huerig-wcs\t1\tnone".to_string(),
        Report::Association(Association::Failed(message)) => {
            format!("huerig-wcs\t1\tfailed\t{}", one_line(message))
        }
        Report::Default(DefaultProfile::Path(path)) => {
            format!("huerig-wcs\t1\tdefault\t{}", one_line(path))
        }
        Report::Default(DefaultProfile::None) => "huerig-wcs\t1\tdefault-none".to_string(),
        Report::Default(DefaultProfile::Failed(message)) => {
            format!("huerig-wcs\t1\tdefault-failed\t{}", one_line(message))
        }
        Report::InstallFailed(message) => {
            format!("huerig-wcs\t1\tinstall-failed\t{}", one_line(message))
        }
        Report::AssociateFailed(message) => {
            format!("huerig-wcs\t1\tassociate-failed\t{}", one_line(message))
        }
        Report::FailedArgs => {
            "huerig-wcs\t1\tfailed\tmissing device key or profile path".to_string()
        }
    };
    println!("{line}");
}

fn identify(source: &Path, reported: &str) -> Association {
    let source_info = match load_profile(source) {
        Ok(info) => info,
        Err(error) => {
            return Association::Failed(format!("cannot read the profile: {error}"));
        }
    };
    let resolved = resolve_installed(reported);
    match load_profile(&resolved) {
        Ok(other) if same_identity(&source_info, &other) => Association::Same {
            path: resolved.display().to_string(),
        },
        Ok(_) => Association::Other {
            path: resolved.display().to_string(),
        },
        Err(error) => Association::Failed(format!(
            "assigned profile {reported} cannot be read: {error}"
        )),
    }
}

fn same_identity(source: &ProfileInfo, other: &ProfileInfo) -> bool {
    source.profile_id == other.profile_id && source.byte_len == other.byte_len
}

fn resolve_installed(reported: &str) -> PathBuf {
    let direct = PathBuf::from(reported);
    if direct.is_file() {
        return direct;
    }
    if let Some(directory) = color_directory() {
        let installed = directory.join(reported);
        if installed.is_file() {
            return installed;
        }
    }
    direct
}

fn default_name(device_key: &str) -> Result<Option<String>, u32> {
    let mut last_error = None;
    let mut missing = false;
    for key in key_forms(device_key) {
        let scope = match scope_for(&key) {
            Ok(scope) => scope,
            Err(code) => {
                last_error = Some(code);
                continue;
            }
        };
        match profile_name(&key, scope) {
            Ok(Some(name)) => return Ok(Some(name)),
            Ok(None) => missing = true,
            Err(code) => last_error = Some(code),
        }
    }
    if missing {
        Ok(None)
    } else {
        Err(last_error.unwrap_or(0))
    }
}

fn open_scope(device_key: &str) -> Result<(String, i32), u32> {
    let mut last_error = 0u32;
    for key in key_forms(device_key) {
        match scope_for(&key) {
            Ok(scope) => return Ok((key, scope)),
            Err(code) => last_error = code,
        }
    }
    Err(last_error)
}

fn scope_for(device_key: &str) -> Result<i32, u32> {
    let key = to_wide(device_key);
    let mut per_user = 0i32;
    let ok = unsafe { WcsGetUsePerUserProfiles(key.as_ptr(), CLASS_MONITOR, &mut per_user) };
    if ok == 0 {
        return Err(unsafe { GetLastError() });
    }
    Ok(if per_user != 0 {
        WCS_PROFILE_MANAGEMENT_SCOPE_CURRENT_USER
    } else {
        WCS_PROFILE_MANAGEMENT_SCOPE_SYSTEM_WIDE
    })
}

fn profile_name(device_key: &str, scope: i32) -> Result<Option<String>, u32> {
    let key = to_wide(device_key);
    let mut bytes = 0u32;
    let ok = unsafe {
        WcsGetDefaultColorProfileSize(scope, key.as_ptr(), CPT_ICC, CPST_NONE, 0, &mut bytes)
    };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        if code == 0 || code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        return Err(code);
    }
    if bytes <= 2 {
        return Ok(None);
    }
    let mut buffer = vec![0u16; (bytes as usize / 2) + 1];
    let ok = unsafe {
        WcsGetDefaultColorProfile(
            scope,
            key.as_ptr(),
            CPT_ICC,
            CPST_NONE,
            0,
            bytes,
            buffer.as_mut_ptr(),
        )
    };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        if code == 0 || code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        return Err(code);
    }
    let name = wide_to_string(&buffer);
    if name.is_empty() {
        Ok(None)
    } else {
        Ok(Some(name))
    }
}

fn is_default(device_key: &str, scope: i32, file_name: &str) -> bool {
    match profile_name(device_key, scope) {
        Ok(Some(name)) => file_label(&name).eq_ignore_ascii_case(file_name),
        _ => false,
    }
}

fn install_profile(profile: &Path) -> Result<(), u32> {
    #[cfg(test)]
    {
        let _ = profile;
        panic!("test se pokusil instalovat profil");
    }
    #[cfg(not(test))]
    {
        let path = to_wide(&profile.display().to_string());
        let ok = unsafe {
            windows_sys::Win32::UI::ColorSystem::InstallColorProfileW(ptr::null(), path.as_ptr())
        };
        if ok == 0 {
            Err(unsafe { GetLastError() })
        } else {
            Ok(())
        }
    }
}

fn associate(device_key: &str, scope: i32, file_name: &str) -> Result<(), u32> {
    #[cfg(test)]
    {
        let _ = (device_key, scope, file_name);
        panic!("test se pokusil přiřadit profil");
    }
    #[cfg(not(test))]
    {
        let key = to_wide(device_key);
        let name = to_wide(file_name);
        let ok = unsafe {
            windows_sys::Win32::UI::ColorSystem::WcsAssociateColorProfileWithDevice(
                scope,
                name.as_ptr(),
                key.as_ptr(),
            )
        };
        if ok == 0 {
            Err(unsafe { GetLastError() })
        } else {
            Ok(())
        }
    }
}

fn disassociate(device_key: &str, scope: i32, file_name: &str) -> Result<(), u32> {
    #[cfg(test)]
    {
        let _ = (device_key, scope, file_name);
        panic!("test se pokusil odebrat profil");
    }
    #[cfg(not(test))]
    {
        let key = to_wide(device_key);
        let name = to_wide(file_name);
        let ok = unsafe {
            windows_sys::Win32::UI::ColorSystem::WcsDisassociateColorProfileFromDevice(
                scope,
                name.as_ptr(),
                key.as_ptr(),
            )
        };
        if ok == 0 {
            Err(unsafe { GetLastError() })
        } else {
            Ok(())
        }
    }
}

fn color_directory() -> Option<PathBuf> {
    let mut buffer = vec![0u16; 260];
    let mut chars = buffer.len() as u32;
    let ok = unsafe { GetColorDirectoryW(ptr::null(), buffer.as_mut_ptr(), &mut chars) };
    if ok == 0 {
        if chars as usize > buffer.len() {
            buffer.resize(chars as usize, 0);
            let ok = unsafe { GetColorDirectoryW(ptr::null(), buffer.as_mut_ptr(), &mut chars) };
            if ok == 0 {
                return None;
            }
        } else {
            return None;
        }
    }
    let path = wide_to_string(&buffer);
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

fn key_forms(device_key: &str) -> Vec<String> {
    let mut forms = vec![device_key.to_string()];
    let prefix = r"\Registry\Machine\";
    if device_key.len() > prefix.len() && device_key[..prefix.len()].eq_ignore_ascii_case(prefix) {
        forms.push(device_key[prefix.len()..].to_string());
    }
    forms
}

fn file_label(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

fn one_line(message: &str) -> String {
    message.replace(['\t', '\r', '\n'], " ")
}

fn to_wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_to_string(value: &[u16]) -> String {
    let end = value
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(value.len());
    String::from_utf16_lossy(&value[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_identity_and_install_failure() {
        let same = parse_report("huerig-wcs\t1\tsame\tC:\\color\\a.icm").expect("same");
        assert_eq!(same.text(), "Windows is using this profile");
        assert!(!same.bad());
        let install = parse_report("huerig-wcs\t1\tinstall-failed\tProfile install failed (5)")
            .expect("install");
        assert!(install.text().starts_with("Profile install"));
        assert!(install.bad());
        let associate =
            parse_report("noise\nhuerig-wcs\t1\tassociate-failed\tProfile assignment failed (5)")
                .expect("associate");
        assert!(associate.text().starts_with("Profile assignment"));
        let default = parse_report(
            "huerig-wcs\t1\tdefault\tC:\\Windows\\System32\\spool\\drivers\\color\\a.icm",
        )
        .expect("default");
        assert_eq!(
            default,
            Report::Default(DefaultProfile::Path(
                r"C:\Windows\System32\spool\drivers\color\a.icm".to_string()
            ))
        );
        assert!(!default.bad());
        let missing = parse_report("huerig-wcs\t1\tdefault-none").expect("default-none");
        assert_eq!(missing, Report::Default(DefaultProfile::None));
        let failed = parse_report("huerig-wcs\t1\tdefault-failed\tDotaz selhal").expect("failed");
        assert!(failed.bad());
    }

    #[test]
    fn the_stored_profile_matches_its_own_bytes() {
        let path = Path::new(crate::icc::DEFAULT_PROFILE);
        if !path.is_file() {
            return;
        }
        let association = identify(path, path.to_str().expect("cesta"));
        assert!(
            matches!(association, Association::Same { .. }),
            "{}",
            association.label()
        );
    }

    #[test]
    fn queries_attached_displays_without_installing() {
        let path = Path::new(crate::icc::DEFAULT_PROFILE);
        if !path.is_file() {
            return;
        }
        let displays = crate::displays::list_displays().expect("displeje");
        assert!(!displays.is_empty());
        for display in displays {
            let association = query(&display.device_key, path);
            assert!(
                !matches!(association, Association::Failed(_)),
                "{}: {}",
                display.gdi_device,
                association.label()
            );
            let assigned = default_profile(&display.device_key);
            assert!(
                !matches!(assigned, DefaultProfile::Failed(_)),
                "{}: {}",
                display.gdi_device,
                Report::Default(assigned).text()
            );
        }
    }
}
