//! Which ICC file belongs to one display.
//!
//! A saved choice wins when the file is still there. Otherwise the working
//! profile is the one Windows currently associates with that device key.

use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub path: Option<String>,
    pub note: Option<String>,
    pub chosen: bool,
}

pub fn resolve(saved: Option<&str>, windows: Option<&str>, saved_exists: bool) -> Resolved {
    if let Some(saved) = saved.filter(|path| !path.is_empty()) {
        if saved_exists {
            return Resolved {
                path: Some(saved.to_string()),
                note: None,
                chosen: true,
            };
        }
        return Resolved {
            path: windows.filter(|path| !path.is_empty()).map(str::to_string),
            note: Some(format!("saved profile is missing: {saved}")),
            chosen: false,
        };
    }
    Resolved {
        path: windows.filter(|path| !path.is_empty()).map(str::to_string),
        note: None,
        chosen: false,
    }
}

pub fn saved_file_exists(path: &str) -> bool {
    Path::new(path).is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_path_wins_when_the_file_exists() {
        let resolved = resolve(
            Some(r"C:\profiles\picked.icm"),
            Some(r"C:\profiles\windows.icm"),
            true,
        );
        assert_eq!(resolved.path.as_deref(), Some(r"C:\profiles\picked.icm"));
        assert!(resolved.chosen);
        assert!(resolved.note.is_none());
    }

    #[test]
    fn missing_saved_file_falls_back_to_windows() {
        let resolved = resolve(
            Some(r"C:\profiles\gone.icm"),
            Some(r"C:\profiles\windows.icm"),
            false,
        );
        assert_eq!(resolved.path.as_deref(), Some(r"C:\profiles\windows.icm"));
        assert!(!resolved.chosen);
        assert!(
            resolved
                .note
                .as_deref()
                .is_some_and(|note| note.contains("missing"))
        );
    }

    #[test]
    fn without_a_saved_choice_or_windows_profile_there_is_no_working_file() {
        let resolved = resolve(None, None, false);
        assert!(resolved.path.is_none());
        assert!(!resolved.chosen);
    }
}
