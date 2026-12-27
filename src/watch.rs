//! Periodic ramp watch and the programs that must be left alone while they run.
//!
//! Known calibrators, f.lux and `dccw.exe` only pause writes. A line ending
//! with `reset` loads a linear ramp until that process exits.
//! madVR is detected by process name and by the `madHcNetQueueWindow` class.
//! Windows are not enumerated for anything else.

use std::collections::HashSet;

use crate::displays::AdvancedColor;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE, LPARAM};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClassNameW};

const MADVR_CLASS: &str = "madHcNetQueueWindow";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Do not write the ramp while this process runs.
    Pause,
    /// Replace the ramp with a linear one until the process exits.
    Linear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub name: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Active {
    pub name: String,
    pub kind: Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Leave,
    Restore,
    Linear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Good,
    Bad,
    Warn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Unchecked,
    Applied,
    Restored,
    Warn,
    Process,
    Exception,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub text: String,
    pub tone: Tone,
    pub mark: Mark,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusDisplay {
    pub name: String,
    pub gdi: String,
    pub color: AdvancedColor,
}

pub fn unchecked() -> Status {
    Status {
        text: "Calibration not checked.".to_string(),
        tone: Tone::Bad,
        mark: Mark::Unchecked,
    }
}

pub fn status_line(
    blocked: &[Active],
    displays: &[StatusDisplay],
    wrote: usize,
    watched: usize,
    error: Option<&str>,
) -> Status {
    if let Some(error) = error {
        return Status {
            text: error.to_string(),
            tone: Tone::Bad,
            mark: Mark::Error,
        };
    }
    if !blocked.is_empty() {
        let names = blocked
            .iter()
            .map(|active| active.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let linear = blocked.iter().any(|active| active.kind == Kind::Linear);
        let text = match (linear, blocked.len() > 1) {
            (true, true) => format!("Calibration not applied, blocked by exceptions: {names}"),
            (true, false) => format!("Calibration not applied, blocked by exception: {names}"),
            (false, true) => format!("Calibration not applied, blocked by processes: {names}"),
            (false, false) => format!("Calibration not applied, blocked by process: {names}"),
        };
        return Status {
            text,
            tone: Tone::Warn,
            mark: if linear {
                Mark::Exception
            } else {
                Mark::Process
            },
        };
    }
    if let Some(text) = system_status(displays) {
        return Status {
            text,
            tone: Tone::Warn,
            mark: Mark::Warn,
        };
    }
    if watched == 0 {
        return Status {
            text: "No display has a loaded profile. Huerig is not checking the calibration."
                .to_string(),
            tone: Tone::Warn,
            mark: Mark::Warn,
        };
    }
    if wrote > 0 {
        Status {
            text: if wrote > 1 {
                "Calibrations restored.".to_string()
            } else {
                "Calibration restored.".to_string()
            },
            tone: Tone::Good,
            mark: Mark::Restored,
        }
    } else {
        Status {
            text: if watched > 1 {
                "Calibrations applied.".to_string()
            } else {
                "Calibration applied.".to_string()
            },
            tone: Tone::Good,
            mark: Mark::Applied,
        }
    }
}

fn system_status(displays: &[StatusDisplay]) -> Option<String> {
    let controlled: Vec<&StatusDisplay> = displays
        .iter()
        .filter(|display| system_mode(display.color).is_some())
        .collect();
    if controlled.is_empty() {
        return None;
    }
    let all = controlled.len() == displays.len();
    let hdr: Vec<&StatusDisplay> = controlled
        .iter()
        .copied()
        .filter(|display| system_mode(display.color) == Some("HDR"))
        .collect();
    let advanced: Vec<&StatusDisplay> = controlled
        .iter()
        .copied()
        .filter(|display| system_mode(display.color) == Some("Advanced Color"))
        .collect();
    let plural = if controlled.len() > 1 {
        "calibrations controlled by system."
    } else {
        "calibration controlled by system."
    };
    if all && advanced.is_empty() {
        return Some(if controlled.len() > 1 {
            "HDR enabled, calibrations controlled by system.".to_string()
        } else {
            "HDR enabled, calibration controlled by system.".to_string()
        });
    }
    if all && hdr.is_empty() {
        return Some(if controlled.len() > 1 {
            "Advanced Color enabled, calibrations controlled by system.".to_string()
        } else {
            "Advanced Color enabled, calibration controlled by system.".to_string()
        });
    }
    let mut parts = Vec::new();
    if !hdr.is_empty() {
        parts.push(format!("HDR enabled on {}.", join_names(&hdr, displays)));
    }
    if !advanced.is_empty() {
        parts.push(format!(
            "Advanced Color enabled on {}.",
            join_names(&advanced, displays)
        ));
    }
    if parts.len() == 1 && !all {
        let mode = if hdr.is_empty() {
            "Advanced Color"
        } else {
            "HDR"
        };
        let names = join_names(if hdr.is_empty() { &advanced } else { &hdr }, displays);
        return Some(format!("{mode} enabled on {names}, {plural}"));
    }
    Some(format!("{} {}", parts.join(" "), capitalize_first(plural)))
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn system_mode(color: AdvancedColor) -> Option<&'static str> {
    match color {
        AdvancedColor::On("HDR") => Some("HDR"),
        AdvancedColor::On(_) => Some("Advanced Color"),
        AdvancedColor::Off | AdvancedColor::Unknown => None,
    }
}

fn join_names(group: &[&StatusDisplay], all: &[StatusDisplay]) -> String {
    let labels: Vec<String> = group
        .iter()
        .map(|display| unique_name(display, all))
        .collect();
    match labels.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [left, right] => format!("{left} and {right}"),
        _ => {
            let (last, head) = labels.split_last().expect("names");
            format!("{} and {last}", head.join(", "))
        }
    }
}

fn unique_name(display: &StatusDisplay, all: &[StatusDisplay]) -> String {
    let clash = all
        .iter()
        .filter(|other| other.name == display.name)
        .count()
        > 1;
    if clash {
        format!("{} ({})", display.name, display.gdi)
    } else {
        display.name.clone()
    }
}

pub fn builtin_rules() -> Vec<Rule> {
    [
        "basiccolor display.exe",
        "calclient.exe",
        "coloreyes display pro.exe",
        "colorhcfr.exe",
        "colormunkidisplay.exe",
        "colornavigator.exe",
        "cpkeeper.exe",
        "dell ultrasharp calibration solution.exe",
        "hp_dreamcolor_calibration_solution.exe",
        "i1profiler.exe",
        "icolordisplay.exe",
        "spectraview.exe",
        "spectraview profiler.exe",
        "spyder3elite.exe",
        "spyder3express.exe",
        "spyder3pro.exe",
        "spyder4elite.exe",
        "spyder4express.exe",
        "spyder4pro.exe",
        "spyder5elite.exe",
        "spyder5express.exe",
        "spyder5pro.exe",
        "spyderxelite.exe",
        "spyderxpro.exe",
        "dispcal.exe",
        "dispread.exe",
        "dispwin.exe",
        "flux.exe",
        "dccw.exe",
        "madhcctrl.exe",
        "madvr.exe",
    ]
    .into_iter()
    .map(|name| Rule {
        name: name.to_string(),
        kind: Kind::Pause,
    })
    .collect()
}

pub fn default_exception_lines() -> Vec<String> {
    builtin_rules().into_iter().map(|rule| rule.name).collect()
}

pub fn rules_from_lines(lines: &[String]) -> Vec<Rule> {
    let mut rules = Vec::new();
    for line in lines {
        if let Some(rule) = rule_from_line(line) {
            rules.retain(|existing: &Rule| existing.name != rule.name);
            rules.push(rule);
        }
    }
    rules
}

fn rule_from_line(line: &str) -> Option<Rule> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let reset = line
        .rsplit_once(char::is_whitespace)
        .is_some_and(|(_, last)| last.eq_ignore_ascii_case("reset"));
    let name = if reset {
        line.rsplit_once(char::is_whitespace)
            .map(|(name, _)| name.trim())
            .unwrap_or(line)
    } else {
        line
    };
    if name.is_empty() {
        return None;
    }
    Some(Rule {
        name: name.to_lowercase(),
        kind: if reset { Kind::Linear } else { Kind::Pause },
    })
}

pub fn add_missing_defaults(lines: &[String]) -> Vec<String> {
    let mut next = lines.to_vec();
    let present: HashSet<String> = rules_from_lines(lines)
        .into_iter()
        .map(|rule| rule.name)
        .collect();
    for name in default_exception_lines() {
        if !present.contains(&name.to_lowercase()) {
            next.push(name);
        }
    }
    next
}

/// A linear exception wins over a pause. madVR's window counts as a pause.
pub fn matching(running: &HashSet<String>, madvr_window: bool, rules: &[Rule]) -> Vec<Active> {
    let mut linear = Vec::new();
    let mut paused = Vec::new();
    for rule in rules {
        if !running.contains(&rule.name) {
            continue;
        }
        let active = Active {
            name: rule.name.clone(),
            kind: rule.kind,
        };
        if rule.kind == Kind::Linear {
            linear.push(active);
        } else {
            paused.push(active);
        }
    }
    if !linear.is_empty() {
        return linear;
    }
    if madvr_window
        && !paused
            .iter()
            .any(|active| active.name.eq_ignore_ascii_case("madvr") || active.name == "madVR")
    {
        paused.push(Active {
            name: "madVR".to_string(),
            kind: Kind::Pause,
        });
    }
    paused
}

pub fn order_of(blocked: &[Active]) -> Order {
    if blocked.iter().any(|active| active.kind == Kind::Linear) {
        Order::Linear
    } else if blocked.is_empty() {
        Order::Restore
    } else {
        Order::Leave
    }
}

pub fn process_names() -> Result<HashSet<String>, String> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot == INVALID_HANDLE_VALUE {
            return Err(format!("cannot read the process list ({})", GetLastError()));
        }
        let mut names = HashSet::new();
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..PROCESSENTRY32W::default()
        };
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                names.insert(wide_to_string(&entry.szExeFile).to_lowercase());
                entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
        Ok(names)
    }
}

pub fn madvr_window_open() -> bool {
    let mut found = false;
    unsafe {
        EnumWindows(Some(find_madvr), &mut found as *mut bool as LPARAM);
    }
    found
}

unsafe extern "system" fn find_madvr(
    hwnd: windows_sys::Win32::Foundation::HWND,
    data: LPARAM,
) -> i32 {
    let mut buffer = [0u16; 64];
    let length = unsafe { GetClassNameW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32) };
    if length > 0 {
        let name = String::from_utf16_lossy(&buffer[..length as usize]);
        if name == MADVR_CLASS {
            unsafe {
                *(data as *mut bool) = true;
            }
            return 0;
        }
    }
    1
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
    fn linear_exception_wins_and_madvr_window_pauses() {
        let mut lines = default_exception_lines();
        lines.push("Game.exe reset".to_string());
        let rules = rules_from_lines(&lines);
        let mut running = HashSet::new();
        running.insert("flux.exe".to_string());
        running.insert("game.exe".to_string());
        let blocked = matching(&running, false, &rules);
        assert_eq!(blocked.len(), 1);
        assert_eq!(blocked[0].kind, Kind::Linear);
        assert_eq!(blocked[0].name, "game.exe");
        assert_eq!(order_of(&blocked), Order::Linear);

        running.clear();
        running.insert("flux.exe".to_string());
        running.insert("dccw.exe".to_string());
        let paused = matching(&running, false, &rules);
        assert_eq!(paused.len(), 2);
        assert_eq!(order_of(&paused), Order::Leave);

        let madvr = matching(&HashSet::new(), true, &rules);
        assert_eq!(madvr[0].name, "madVR");
        assert_eq!(order_of(&[]), Order::Restore);
    }

    #[test]
    fn deleted_default_process_does_not_pause() {
        let lines = vec!["dccw.exe".to_string()];
        let rules = rules_from_lines(&lines);
        let mut running = HashSet::new();
        running.insert("flux.exe".to_string());
        assert!(matching(&running, false, &rules).is_empty());
    }

    #[test]
    fn add_default_processes_fills_only_missing_names() {
        let lines = vec!["flux.exe reset".to_string(), "hra.exe".to_string()];
        let next = add_missing_defaults(&lines);
        assert!(next.iter().any(|line| line == "flux.exe reset"));
        assert!(next.iter().any(|line| line == "hra.exe"));
        assert!(next.iter().any(|line| line == "dccw.exe"));
        assert_eq!(
            next.iter()
                .filter(|line| line.to_lowercase().starts_with("flux.exe"))
                .count(),
            1
        );
    }

    #[test]
    fn status_says_when_the_ramp_was_left_alone() {
        let display = StatusDisplay {
            name: "LG ULTRAFINE".to_string(),
            gdi: r"\\.\DISPLAY1".to_string(),
            color: AdvancedColor::Off,
        };
        assert_eq!(
            status_line(&[], &[display.clone()], 0, 1, None).text,
            "Calibration applied."
        );
        assert_eq!(
            status_line(&[], &[display.clone()], 1, 1, None).text,
            "Calibration restored."
        );
        let paused = Active {
            name: "flux.exe".to_string(),
            kind: Kind::Pause,
        };
        assert!(
            status_line(&[paused], &[display], 0, 1, None)
                .text
                .contains("flux.exe")
        );
        assert_eq!(status_line(&[], &[], 0, 0, Some("chyba")).tone, Tone::Bad);
        assert_eq!(unchecked().text, "Calibration not checked.");
    }

    #[test]
    fn lists_running_processes_without_a_window_scan_for_each() {
        let names = process_names().expect("procesy");
        let own = std::env::current_exe().expect("exe");
        let own = own
            .file_name()
            .and_then(|name| name.to_str())
            .expect("nazev");
        assert!(names.contains(&own.to_lowercase()), "v seznamu chybí {own}");
        let _ = madvr_window_open();
    }
}
