//! Huerig: tray icon, per-display profiles, ramp check, and WCS association.

#![windows_subsystem = "windows"]

mod choice;
mod displays;
mod icc;
mod icons;
mod locale;
mod startup;
mod ui;
mod watch;
mod wcs;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::Duration;
use std::time::Instant;

use displays::{AdvancedColor, DisplayStatus, RampVerdict};
use eframe::egui;
use icc::{ProfileInfo, load_profile};
use icons::{Pictures, TrayTone};
use locale::TrayMode;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use watch::{Mark, Status as WatchStatus, Tone};
use wcs::{Association, DefaultProfile};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    TranslateMessage, WM_QUIT,
};

const TRAY_GUID: u128 = 0x4c1e_8a7b_9d32_4f6e_a1c0_7b5e_2d9f_1846;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = wcs::cli(&args) {
        std::process::exit(code);
    }

    let mut runtime = Runtime::new();
    let _ = startup::sync_run_at_startup(runtime.settings.run_at_startup);
    runtime.reload_displays(true);
    runtime.run_watch();
    runtime.sync_trays();
    if runtime.tray_error.is_some() {
        runtime.open_window = true;
    }

    loop {
        if runtime.quit {
            runtime.shutdown();
        }
        if runtime.open_window {
            runtime.open_window = false;
            if let Err(error) = run_window(&mut runtime) {
                runtime.tray_error = Some(error.to_string());
            }
            runtime.window_open = false;
            runtime.sync_trays();
            continue;
        }
        pump_messages();
        runtime.poll_menu(None);
        runtime.tick_background();
        wait_for_messages(200);
    }
}

struct TraySlot {
    key: String,
    icon: TrayIcon,
}

struct Runtime {
    trays: Vec<TraySlot>,
    pictures: Option<Pictures>,
    show_id: MenuId,
    quit_id: MenuId,
    tray_error: Option<String>,
    displays: Option<Result<Vec<BoundDisplay>, String>>,
    refresh_displays: bool,
    note: Option<Note>,
    job: Option<Job>,
    watch: WatchStatus,
    next_ramp: Instant,
    next_wcs: Instant,
    window_open: bool,
    open_window: bool,
    quit: bool,
    visual_tests: HashMap<String, displays::VisualTest>,
    watch_block: Option<String>,
    settings: locale::Settings,
    settings_open: bool,
    name_drafts: HashMap<String, String>,
    lang_draft: locale::Lang,
    exceptions_draft: String,
    run_at_startup_draft: bool,
    tray_mode_draft: TrayMode,
    tray_icons_draft: HashMap<String, bool>,
    identify_until: Option<Instant>,
    fit_window: u8,
}

use ui::{BoundDisplay, Note};

enum Job {
    Ramp {
        gdi: String,
        device_key: String,
    },
    Assign {
        gdi: String,
        device_key: String,
    },
    Pick {
        gdi: String,
        device_key: String,
    },
    Visual {
        gdi: String,
        device_key: String,
        test: displays::VisualTest,
    },
}

impl Runtime {
    fn new() -> Self {
        let pictures = Pictures::load().ok();
        Self {
            trays: Vec::new(),
            pictures,
            show_id: MenuId::new("open"),
            quit_id: MenuId::new("quit"),
            tray_error: None,
            displays: None,
            refresh_displays: false,
            note: None,
            job: None,
            watch: watch::unchecked(),
            next_ramp: Instant::now(),
            next_wcs: Instant::now() + Duration::from_secs(60),
            window_open: false,
            open_window: false,
            quit: false,
            visual_tests: HashMap::new(),
            watch_block: None,
            settings: locale::load_settings(),
            settings_open: false,
            name_drafts: HashMap::new(),
            lang_draft: locale::Lang::En,
            exceptions_draft: String::new(),
            run_at_startup_draft: false,
            tray_mode_draft: TrayMode::Single,
            tray_icons_draft: HashMap::new(),
            identify_until: None,
            fit_window: 0,
        }
    }

    fn shutdown(&mut self) -> ! {
        self.restore_visual_tests();
        self.trays.clear();
        std::process::exit(0);
    }

    fn tick_background(&mut self) {
        if let Some(job) = self.job.take() {
            self.note = Some(self.run_job(job));
            self.refresh_displays = true;
        }
        if self.refresh_displays {
            self.refresh_displays = false;
            self.reload_displays(true);
            self.next_wcs = Instant::now() + Duration::from_secs(60);
            self.next_ramp = Instant::now() + Duration::from_secs(5);
        } else if self.next_ramp <= Instant::now() {
            self.next_ramp = Instant::now() + Duration::from_secs(5);
            self.run_watch();
        }
        if self.window_open && self.next_wcs <= Instant::now() {
            if self.displays.is_none() {
                self.reload_displays(true);
            } else {
                self.refresh_associations();
            }
        }
        if self
            .identify_until
            .is_some_and(|until| until <= Instant::now())
        {
            self.identify_until = None;
        }
        self.sync_trays();
    }

    fn poll_menu(&mut self, ctx: Option<&egui::Context>) {
        let receiver = MenuEvent::receiver();
        while let Ok(event) = receiver.try_recv() {
            if event.id == self.show_id {
                self.refresh_displays = true;
                if self.window_open {
                    if let Some(ctx) = ctx {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                } else {
                    self.open_window = true;
                }
            } else if event.id == self.quit_id {
                self.quit = true;
                if let Some(ctx) = ctx {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    self.shutdown();
                }
            }
        }
    }

    fn wanted_tray_keys(&self) -> Vec<String> {
        if self.settings.tray_mode == TrayMode::PerDisplay
            && let Some(Ok(displays)) = self.displays.as_ref()
        {
            let keys: Vec<String> = displays
                .iter()
                .filter(|display| {
                    self.settings
                        .tray_icon_on(&display.status.listed.device_key)
                })
                .map(|display| display.status.listed.device_key.clone())
                .collect();
            if !keys.is_empty() {
                return keys;
            }
        }
        vec!["single".to_string()]
    }

    fn sync_trays(&mut self) {
        let wanted = self.wanted_tray_keys();
        let current: Vec<String> = self.trays.iter().map(|slot| slot.key.clone()).collect();
        if current != wanted {
            self.trays.clear();
            match self.build_trays(&wanted) {
                Ok(trays) => {
                    self.trays = trays;
                    self.tray_error = None;
                }
                Err(error) => {
                    self.tray_error = Some(error);
                    if !self.window_open {
                        self.open_window = true;
                    }
                    return;
                }
            }
        }
        self.refresh_tray_look();
    }

    fn build_trays(&self, keys: &[String]) -> Result<Vec<TraySlot>, String> {
        let pictures = self
            .pictures
            .as_ref()
            .ok_or_else(|| "cannot read the icon".to_string())?;
        let mut trays = Vec::new();
        for key in keys {
            let (rgba, tip) = self.tray_picture(pictures, key)?;
            let icon =
                Icon::from_rgba(rgba.2, rgba.0, rgba.1).map_err(|error| error.to_string())?;
            let tray = TrayIconBuilder::new()
                .with_id(key)
                .with_menu(Box::new(self.tray_menu()?))
                .with_icon(icon)
                .with_tooltip(&tip)
                .with_menu_on_left_click(false)
                .with_menu_on_right_click(true)
                .with_guid(guid_for(key))
                .build()
                .map_err(|error| error.to_string())?;
            trays.push(TraySlot {
                key: key.clone(),
                icon: tray,
            });
        }
        Ok(trays)
    }

    fn tray_menu(&self) -> Result<Menu, String> {
        let lang = self.settings.lang();
        let menu = Menu::new();
        menu.append(&MenuItem::with_id(
            self.show_id.clone(),
            locale::text(lang, "Open Huerig"),
            true,
            None,
        ))
        .map_err(|error| error.to_string())?;
        menu.append(&MenuItem::with_id(
            self.quit_id.clone(),
            locale::text(lang, "Quit"),
            true,
            None,
        ))
        .map_err(|error| error.to_string())?;
        Ok(menu)
    }

    fn refresh_tray_look(&mut self) {
        let Some(pictures) = self.pictures.clone() else {
            return;
        };
        let keys: Vec<String> = self.trays.iter().map(|slot| slot.key.clone()).collect();
        let looks: Vec<Result<((u32, u32, Vec<u8>), String), String>> = keys
            .iter()
            .map(|key| self.tray_picture(&pictures, key))
            .collect();
        for (slot, look) in self.trays.iter().zip(looks) {
            if let Ok((rgba, tip)) = look {
                if let Ok(icon) = Icon::from_rgba(rgba.2, rgba.0, rgba.1) {
                    let _ = slot.icon.set_icon(Some(icon));
                }
                let _ = slot.icon.set_tooltip(Some(tip));
            }
        }
    }

    fn tray_picture(
        &self,
        pictures: &Pictures,
        key: &str,
    ) -> Result<((u32, u32, Vec<u8>), String), String> {
        if key == "single" {
            let rgba = pictures.single_tray(self.single_tone())?;
            Ok((rgba, self.single_tooltip()))
        } else {
            let display = self.display_by_key(key);
            let number = display
                .map(|display| icons::display_number(&display.status.listed.gdi_device))
                .unwrap_or_else(|| "?".to_string());
            let tone = display
                .map(|display| self.display_tone(display))
                .unwrap_or(TrayTone::Bad);
            let rgba = pictures.display_tray(&number, tone)?;
            Ok((rgba, self.display_tooltip(key)))
        }
    }

    fn single_tone(&self) -> TrayTone {
        if !self.visual_tests.is_empty() {
            return TrayTone::Bad;
        }
        match self.watch.mark {
            Mark::Applied | Mark::Restored => TrayTone::Good,
            Mark::Warn | Mark::Process | Mark::Exception => TrayTone::Warn,
            Mark::Unchecked | Mark::Error => TrayTone::Bad,
        }
    }

    fn single_tooltip(&self) -> String {
        let lang = self.settings.lang();
        let mut text = locale::say(lang, &self.watch.text);
        if !self.visual_tests.is_empty() {
            let mut labels: Vec<String> = self
                .visual_tests
                .values()
                .map(|test| locale::say(lang, test.running_label()))
                .collect();
            labels.sort();
            labels.dedup();
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&labels.join("\n"));
        }
        text
    }

    fn display_tone(&self, display: &BoundDisplay) -> TrayTone {
        let key = &display.status.listed.device_key;
        if self.visual_tests.contains_key(key) {
            return TrayTone::Bad;
        }
        if matches!(display.status.advanced_color, AdvancedColor::On(_)) {
            return TrayTone::Warn;
        }
        match &display.status.ramp {
            RampVerdict::Match | RampVerdict::MatchQuantized { .. } => TrayTone::Good,
            RampVerdict::Skipped(_) => TrayTone::Warn,
            RampVerdict::Mismatch { .. } | RampVerdict::Unreadable(_) => TrayTone::Bad,
        }
    }

    fn display_tooltip(&self, key: &str) -> String {
        let lang = self.settings.lang();
        let Some(display) = self.display_by_key(key) else {
            return "Huerig".to_string();
        };
        let name = self
            .settings
            .names
            .get(key)
            .filter(|name| !name.is_empty())
            .cloned()
            .unwrap_or_else(|| display.status.listed.name.clone());
        let status = if let Some(test) = self.visual_tests.get(key) {
            locale::say(lang, test.running_label())
        } else if matches!(display.status.advanced_color, AdvancedColor::On("HDR")) {
            locale::text(lang, "HDR enabled, calibration controlled by system.").to_string()
        } else if matches!(display.status.advanced_color, AdvancedColor::On(_)) {
            locale::text(
                lang,
                "Advanced Color enabled, calibration controlled by system.",
            )
            .to_string()
        } else {
            match &display.status.ramp {
                RampVerdict::Match => locale::text(lang, "Matches profile.").to_string(),
                RampVerdict::MatchQuantized { .. } => {
                    locale::text(lang, "Matches profile after 8-bit rounding.").to_string()
                }
                RampVerdict::Mismatch { .. } => {
                    locale::text(lang, "Does not match profile!").to_string()
                }
                RampVerdict::Unreadable(error) | RampVerdict::Skipped(error) => {
                    locale::say(lang, error)
                }
            }
        };
        format!("{name}\n{status}")
    }

    fn display_by_key(&self, key: &str) -> Option<&BoundDisplay> {
        let Ok(displays) = self.displays.as_ref()? else {
            return None;
        };
        displays
            .iter()
            .find(|display| display.status.listed.device_key == key)
    }

    fn profile_for(&self, device_key: &str) -> Option<&ProfileInfo> {
        let Ok(displays) = self.displays.as_ref()? else {
            return None;
        };
        displays.iter().find_map(|display| {
            if display.status.listed.device_key == device_key {
                display.profile.as_ref()?.as_ref().ok()
            } else {
                None
            }
        })
    }

    fn gdi_for(&self, device_key: &str) -> Option<String> {
        let Ok(displays) = self.displays.as_ref()? else {
            return None;
        };
        displays.iter().find_map(|display| {
            if display.status.listed.device_key == device_key {
                Some(display.status.listed.gdi_device.clone())
            } else {
                None
            }
        })
    }

    fn restore_visual_tests(&mut self) {
        let keys: Vec<String> = self.visual_tests.keys().cloned().collect();
        for key in keys {
            let Some(gdi) = self.gdi_for(&key) else {
                continue;
            };
            if let Some(info) = self.profile_for(&key) {
                let _ = displays::apply_ramp_once(&gdi, &info.vcgt);
            }
        }
        self.visual_tests.clear();
    }

    fn path_for(&self, device_key: &str) -> Option<String> {
        let Ok(displays) = self.displays.as_ref()? else {
            return None;
        };
        displays.iter().find_map(|display| {
            if display.status.listed.device_key == device_key {
                display.working_path.clone()
            } else {
                None
            }
        })
    }

    fn run_job(&mut self, job: Job) -> Note {
        match job {
            Job::Pick { gdi, device_key } => match pick_profile_file(self.settings.lang()) {
                Some(path) => {
                    if let Err(error) =
                        self.save_profile_choice(&device_key, &path.display().to_string())
                    {
                        return note(&gdi, &error, true);
                    }
                    match load_profile(&path) {
                        Ok(_) => note(
                            &gdi,
                            "profile selected, assignment does not change by itself",
                            false,
                        ),
                        Err(error) => note(&gdi, &error, true),
                    }
                }
                None => note(&gdi, "profile choice was cancelled", false),
            },
            Job::Visual {
                gdi,
                device_key,
                test,
            } => {
                if let Some(block) = &self.watch_block {
                    return note(&gdi, &format!("the test cannot start, {block}"), true);
                }
                let Some(vcgt) = self.profile_for(&device_key).map(|info| info.vcgt.clone()) else {
                    return note(&gdi, "The profile for this display is not loaded.", true);
                };
                if self.visual_tests.contains_key(&device_key) {
                    self.visual_tests.remove(&device_key);
                    return match displays::apply_ramp_once(&gdi, &vcgt) {
                        Ok(_) => note(&gdi, "", false),
                        Err(error) => note(&gdi, &error, true),
                    };
                }
                match displays::apply_visual_once(&gdi, test, &vcgt) {
                    Ok(_) => {
                        self.visual_tests.insert(device_key, test);
                        note(&gdi, "", false)
                    }
                    Err(error) => note(&gdi, &error, true),
                }
            }
            Job::Ramp { gdi, device_key } => {
                self.visual_tests.remove(&device_key);
                match self.profile_for(&device_key) {
                    Some(info) => match displays::apply_ramp_once(&gdi, &info.vcgt) {
                        Ok(write) => note(&gdi, write.label(), false),
                        Err(error) => note(&gdi, &error, true),
                    },
                    None => note(&gdi, "The profile for this display is not loaded.", true),
                }
            }
            Job::Assign { gdi, device_key } => {
                let Some(path) = self.path_for(&device_key) else {
                    return note(&gdi, "The profile for this display is not loaded.", true);
                };
                let report = wcs_child(&["--wcs-assign".to_string(), device_key.clone(), path]);
                match report {
                    Ok(wcs::Report::Association(Association::Same { .. })) => {
                        self.visual_tests.remove(&device_key);
                        let ramp = match self.profile_for(&device_key) {
                            Some(info) => match displays::apply_ramp_once(&gdi, &info.vcgt) {
                                Ok(write) => write.label().to_string(),
                                Err(error) => error,
                            },
                            None => "The profile for this display is not loaded.".to_string(),
                        };
                        let bad = ramp != displays::RampWrite::Already.label()
                            && ramp != displays::RampWrite::Written.label();
                        note(&gdi, &format!("Windows is using this profile. {ramp}"), bad)
                    }
                    Ok(report) => note(&gdi, &report.text(), report.bad()),
                    Err(error) => note(&gdi, &error, true),
                }
            }
        }
    }

    fn run_watch(&mut self) {
        let rules = watch::rules_from_lines(&self.settings.exceptions);
        let names = match watch::process_names() {
            Ok(names) => names,
            Err(error) => {
                self.watch = watch::Status {
                    text: error,
                    tone: Tone::Bad,
                    mark: watch::Mark::Error,
                };
                return;
            }
        };
        let blocked = watch::matching(&names, watch::madvr_window_open(), &rules);
        self.watch_block = if blocked.is_empty() {
            None
        } else {
            Some(
                blocked
                    .iter()
                    .map(|active| active.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        };
        if self.displays.is_none() {
            self.reload_displays(false);
        }
        let displays = match displays::list_displays() {
            Ok(displays) => displays,
            Err(error) => {
                self.watch = watch::Status {
                    text: error,
                    tone: Tone::Bad,
                    mark: watch::Mark::Error,
                };
                return;
            }
        };
        let mut wrote = 0usize;
        let mut error = None;
        let mut watched = 0usize;
        match watch::order_of(&blocked) {
            watch::Order::Leave => {}
            watch::Order::Restore => {
                for display in &displays {
                    if let Some(test) = self.visual_tests.get(&display.device_key).copied() {
                        watched += 1;
                        if let Some(info) = self.profile_for(&display.device_key)
                            && let Err(message) =
                                displays::apply_visual_once(&display.gdi_device, test, &info.vcgt)
                        {
                            error = Some(message);
                        }
                        continue;
                    }
                    let Some(info) = self.profile_for(&display.device_key) else {
                        continue;
                    };
                    watched += 1;
                    match displays::apply_ramp_once(&display.gdi_device, &info.vcgt) {
                        Ok(displays::RampWrite::Written) => wrote += 1,
                        Ok(displays::RampWrite::Already) => {}
                        Err(message) => error = Some(message),
                    }
                }
            }
            watch::Order::Linear => {
                self.visual_tests.clear();
                for display in &displays {
                    match displays::apply_linear_once(&display.gdi_device) {
                        Ok(displays::RampWrite::Written) => wrote += 1,
                        Ok(displays::RampWrite::Already) => {}
                        Err(message) => error = Some(message),
                    }
                }
            }
        }
        self.refresh_ramps();
        let status_displays = self.status_displays();
        self.watch =
            watch::status_line(&blocked, &status_displays, wrote, watched, error.as_deref());
    }

    fn status_displays(&self) -> Vec<watch::StatusDisplay> {
        let Some(Ok(displays)) = self.displays.as_ref() else {
            return Vec::new();
        };
        displays
            .iter()
            .map(|display| {
                let listed = &display.status.listed;
                let name = self
                    .settings
                    .names
                    .get(&listed.device_key)
                    .filter(|name| !name.is_empty())
                    .cloned()
                    .unwrap_or_else(|| listed.name.clone());
                watch::StatusDisplay {
                    name,
                    gdi: listed.gdi_device.clone(),
                    color: display.status.advanced_color,
                }
            })
            .collect()
    }

    fn reload_displays(&mut self, follow_windows: bool) {
        let listed = match displays::list_displays() {
            Ok(listed) => listed,
            Err(error) => {
                self.displays = Some(Err(error));
                return;
            }
        };
        let choices = self.settings.profiles.clone();
        let previous = match &self.displays {
            Some(Ok(displays)) => displays.clone(),
            _ => Vec::new(),
        };
        let mut bound = Vec::new();
        for listed in listed {
            let old = previous
                .iter()
                .find(|display| display.status.listed.device_key == listed.device_key);
            bound.push(bind_display(listed, &choices, old, follow_windows));
        }
        self.displays = Some(Ok(bound));
        self.refresh_ramps();
    }

    fn refresh_ramps(&mut self) {
        let Some(Ok(displays)) = self.displays.as_ref() else {
            return;
        };
        let curves: HashMap<String, Result<Option<icc::Vcgt>, String>> = displays
            .iter()
            .map(|display| {
                let key = display.status.listed.device_key.clone();
                let curve = match &display.profile {
                    Some(Ok(info)) => Ok(Some(info.vcgt.clone())),
                    Some(Err(error)) => Err(error.clone()),
                    None => Ok(None),
                };
                (key, curve)
            })
            .collect();
        match displays::inspect_displays(|key| curves.get(key).cloned().unwrap_or(Ok(None))) {
            Ok(status) => {
                if let Some(Ok(displays)) = self.displays.as_mut() {
                    for display in displays {
                        if let Some(fresh) = status.iter().find(|item| {
                            item.listed.device_key == display.status.listed.device_key
                                && item.listed.gdi_device == display.status.listed.gdi_device
                        }) {
                            display.status = fresh.clone();
                        }
                    }
                }
            }
            Err(error) => self.displays = Some(Err(error)),
        }
    }

    fn refresh_associations(&mut self) {
        self.next_wcs = Instant::now() + Duration::from_secs(60);
        let Some(Ok(displays)) = self.displays.as_mut() else {
            return;
        };
        let choices = self.settings.profiles.clone();
        for display in displays.iter_mut() {
            let key = display.status.listed.device_key.clone();
            let windows = match windows_path(&key) {
                Ok(path) => path,
                Err(error) => {
                    display.association = Some(Association::Failed(error));
                    continue;
                }
            };
            let saved = choices.get(&key).map(String::as_str);
            let saved_exists = saved.is_some_and(choice::saved_file_exists);
            let resolved = choice::resolve(saved, windows.as_deref(), saved_exists);
            if !resolved.chosen && resolved.path != display.working_path {
                *display = bind_display(display.status.listed.clone(), &choices, None, true);
                continue;
            }
            display.choice_note = resolved.note;
            display.association = Some(association_for(
                &key,
                display.working_path.as_deref(),
                windows,
            ));
        }
        self.refresh_ramps();
    }

    fn fill_settings_drafts(&mut self) {
        self.lang_draft = self.settings.lang();
        self.exceptions_draft = locale::exceptions_text(&self.settings.exceptions);
        self.run_at_startup_draft = self.settings.run_at_startup;
        self.tray_mode_draft = self.settings.tray_mode;
        self.tray_icons_draft = self.settings.tray_icons.clone();
        self.name_drafts.clear();
        let Some(Ok(displays)) = self.displays.as_ref() else {
            return;
        };
        for display in displays {
            let key = display.status.listed.device_key.clone();
            let name = self.settings.names.get(&key).cloned().unwrap_or_default();
            self.name_drafts.insert(key.clone(), name);
            let on = self.settings.tray_icon_on(&key);
            self.tray_icons_draft.entry(key).or_insert(on);
        }
    }

    fn commit_settings_drafts(&mut self) {
        self.settings.set_lang(self.lang_draft);
        self.settings.exceptions = locale::exceptions_from_text(&self.exceptions_draft);
        self.settings.run_at_startup = self.run_at_startup_draft;
        self.settings.tray_mode = self.tray_mode_draft;
        self.settings.tray_icons = self.tray_icons_draft.clone();
        for (key, draft) in &self.name_drafts {
            let name = draft.trim();
            if name.is_empty() {
                self.settings.names.remove(key);
            } else {
                self.settings.names.insert(key.clone(), name.to_string());
            }
        }
        let _ = locale::save_settings(&self.settings);
        let _ = startup::sync_run_at_startup(self.settings.run_at_startup);
        self.settings_open = false;
        self.trays.clear();
        self.sync_trays();
    }

    fn save_profile_choice(&mut self, device_key: &str, path: &str) -> Result<(), String> {
        if device_key.is_empty() {
            return Err("missing device key, the choice is not saved".to_string());
        }
        self.settings
            .profiles
            .insert(device_key.to_string(), path.to_string());
        locale::save_settings(&self.settings)
    }
}

struct WindowApp<'a> {
    runtime: &'a mut Runtime,
}

impl eframe::App for WindowApp<'_> {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.runtime.poll_menu(Some(ctx));
        if self.runtime.quit {
            self.runtime.restore_visual_tests();
            self.runtime.trays.clear();
            std::process::exit(0);
        }
        self.runtime.tick_background();
        ctx.request_repaint_after(Duration::from_millis(200));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let identify = self
            .runtime
            .identify_until
            .is_some_and(|until| until > Instant::now());
        let (action, fitted_height) = crate::ui::draw_window_fitted(
            ui,
            &mut crate::ui::WindowView {
                tray_error: self.runtime.tray_error.as_deref(),
                watch: &self.runtime.watch,
                displays: self.runtime.displays.as_ref(),
                note: self.runtime.note.as_ref(),
                visual_tests: &self.runtime.visual_tests,
                watch_block: self.runtime.watch_block.as_deref(),
                lang: self.runtime.settings.lang(),
                names: &self.runtime.settings.names,
                settings_open: &mut self.runtime.settings_open,
                name_drafts: &mut self.runtime.name_drafts,
                lang_draft: &mut self.runtime.lang_draft,
                exceptions_draft: &mut self.runtime.exceptions_draft,
                run_at_startup_draft: &mut self.runtime.run_at_startup_draft,
                tray_mode_draft: &mut self.runtime.tray_mode_draft,
                tray_icons_draft: &mut self.runtime.tray_icons_draft,
                identify,
            },
        );
        match action {
            Some(crate::ui::WindowAction::Refresh) => {
                self.runtime.refresh_displays = true;
                ui.ctx().request_repaint();
            }
            Some(crate::ui::WindowAction::Pick { gdi, device_key }) => {
                self.runtime.job = Some(Job::Pick { gdi, device_key });
                ui.ctx().request_repaint();
            }
            Some(crate::ui::WindowAction::Ramp { gdi, device_key }) => {
                self.runtime.job = Some(Job::Ramp { gdi, device_key });
                ui.ctx().request_repaint();
            }
            Some(crate::ui::WindowAction::Assign { gdi, device_key }) => {
                self.runtime.job = Some(Job::Assign { gdi, device_key });
                ui.ctx().request_repaint();
            }
            Some(crate::ui::WindowAction::Visual {
                gdi,
                device_key,
                test,
            }) => {
                self.runtime.job = Some(Job::Visual {
                    gdi,
                    device_key,
                    test,
                });
                ui.ctx().request_repaint();
            }
            Some(crate::ui::WindowAction::OpenSettings) => {
                self.runtime.settings_open = true;
                self.runtime.fill_settings_drafts();
                ui.ctx().request_repaint();
            }
            Some(crate::ui::WindowAction::SaveSettings) => {
                self.runtime.commit_settings_drafts();
                ui.ctx().request_repaint();
            }
            Some(crate::ui::WindowAction::CancelSettings) => {
                self.runtime.settings_open = false;
                ui.ctx().request_repaint();
            }
            Some(crate::ui::WindowAction::AddDefaultProcesses) => {
                let lines = locale::exceptions_from_text(&self.runtime.exceptions_draft);
                self.runtime.exceptions_draft =
                    locale::exceptions_text(&watch::add_missing_defaults(&lines));
                ui.ctx().request_repaint();
            }
            Some(crate::ui::WindowAction::Identify) => {
                self.runtime.identify_until = Some(Instant::now() + Duration::from_secs(7));
                ui.ctx().request_repaint();
            }
            Some(crate::ui::WindowAction::DismissIdentify) => {
                self.runtime.identify_until = None;
                ui.ctx().request_repaint();
            }
            None => {}
        }
        if self.runtime.fit_window > 0 && self.runtime.displays.is_some() {
            fit_main_window(ui.ctx(), fitted_height);
            self.runtime.fit_window -= 1;
            ui.ctx().request_repaint();
        }
    }
}

fn run_window(runtime: &mut Runtime) -> eframe::Result {
    runtime.window_open = true;
    runtime.fit_window = 2;
    runtime.refresh_displays = true;
    runtime.next_wcs = Instant::now();
    let (work_w, work_h) = displays::primary_work_area().unwrap_or((1920, 1080));
    let width = 880.0_f32.min(work_w as f32).max(640.0);
    let height = (work_h as f32).max(320.0);
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Huerig")
        .with_inner_size([width, height])
        .with_min_inner_size([640.0, 320.0]);
    if let Some(pictures) = runtime.pictures.as_ref() {
        let (icon_w, icon_h, rgba) = pictures.window_rgba();
        viewport = viewport.with_icon(egui::IconData {
            width: icon_w,
            height: icon_h,
            rgba,
        });
    }
    let options = eframe::NativeOptions {
        viewport,
        run_and_return: true,
        ..Default::default()
    };
    eframe::run_native(
        "Huerig",
        options,
        Box::new(move |cc| {
            let mut fonts = egui::FontDefinitions::default();
            egui_phosphor_icons::add_fonts(&mut fonts);
            cc.egui_ctx.set_fonts(fonts);
            ui::apply_theme(&cc.egui_ctx);
            Ok(Box::new(WindowApp { runtime }))
        }),
    )
}

fn fit_main_window(ctx: &egui::Context, content_height: f32) {
    let ppp = ctx.pixels_per_point().max(0.1);
    let (work_w, work_h) = displays::primary_work_area().unwrap_or((1920, 1080));
    let chrome =
        ctx.input(
            |input| match (input.viewport().outer_rect, input.viewport().inner_rect) {
                (Some(outer), Some(inner)) => (outer.height() - inner.height()).max(0.0),
                _ => 40.0,
            },
        );
    let max_w = (work_w as f32 / ppp).max(640.0);
    let max_h = (work_h as f32 / ppp - chrome).max(320.0);
    let width = 880.0_f32.min(max_w);
    let height = content_height.ceil().clamp(320.0, max_h);
    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(width, height)));
}

fn bind_display(
    listed: displays::ListedDisplay,
    choices: &HashMap<String, String>,
    previous: Option<&BoundDisplay>,
    follow_windows: bool,
) -> BoundDisplay {
    let key = listed.device_key.clone();
    let saved = choices.get(&key).map(String::as_str);
    let saved_exists = saved.is_some_and(choice::saved_file_exists);
    let windows = if follow_windows || previous.is_none() || saved.is_none() {
        windows_path(&key)
    } else {
        Ok(previous.and_then(|display| match &display.association {
            Some(Association::Same { path } | Association::Other { path }) => Some(path.clone()),
            _ => None,
        }))
    };
    let (windows, windows_error) = match windows {
        Ok(path) => (path, None),
        Err(error) => (None, Some(error)),
    };
    let resolved = choice::resolve(saved, windows.as_deref(), saved_exists);
    let profile = resolved
        .path
        .as_ref()
        .map(|path| load_profile(Path::new(path)));
    let association = match windows_error {
        Some(error) => Association::Failed(error),
        None => association_for(&key, resolved.path.as_deref(), windows),
    };
    BoundDisplay {
        status: DisplayStatus {
            listed,
            advanced_color: displays::AdvancedColor::Unknown,
            ramp: displays::RampVerdict::Skipped("profile is not loaded".to_string()),
        },
        profile,
        working_path: resolved.path,
        choice_note: resolved.note,
        association: Some(association),
    }
}

fn windows_path(device_key: &str) -> Result<Option<String>, String> {
    if device_key.is_empty() {
        return Ok(None);
    }
    match wcs_child(&["--wcs-default".to_string(), device_key.to_string()]) {
        Ok(wcs::Report::Default(DefaultProfile::Path(path))) => Ok(Some(path)),
        Ok(wcs::Report::Default(DefaultProfile::None)) => Ok(None),
        Ok(wcs::Report::Default(DefaultProfile::Failed(error))) => Err(error),
        Ok(report) => Err(report.text()),
        Err(error) => Err(error),
    }
}

fn association_for(
    device_key: &str,
    working: Option<&str>,
    windows: Option<String>,
) -> Association {
    match (working, windows) {
        (Some(path), _) => match wcs_child(&[
            "--wcs-query".to_string(),
            device_key.to_string(),
            path.to_string(),
        ]) {
            Ok(wcs::Report::Association(association)) => association,
            Ok(report) => Association::Failed(report.text()),
            Err(error) => Association::Failed(error),
        },
        (None, Some(path)) => Association::Other { path },
        (None, None) => Association::None,
    }
}

fn note(gdi: &str, text: &str, bad: bool) -> Note {
    Note {
        gdi: gdi.to_string(),
        text: text.to_string(),
        bad,
    }
}

fn wcs_child(args: &[String]) -> Result<wcs::Report, String> {
    let exe =
        std::env::current_exe().map_err(|error| format!("cannot find huerig.exe: {error}"))?;
    let output = std::process::Command::new(exe)
        .args(args)
        .output()
        .map_err(|error| format!("the short process could not start: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    match wcs::parse_report(&stdout) {
        Ok(report) => Ok(report),
        Err(error) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(format!("{error} {stderr}").trim().to_string())
        }
    }
}

fn pick_profile_file(lang: locale::Lang) -> Option<PathBuf> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
        OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    let mut file = vec![0u16; 1024];
    let filter: Vec<u16> = format!("{}\0*.icm;*.icc\0\0", locale::text(lang, "ICC profiles"))
        .encode_utf16()
        .collect();
    let title: Vec<u16> = format!("{}\0", locale::text(lang, "Open profile"))
        .encode_utf16()
        .collect();
    let mut dialog = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: file.as_mut_ptr(),
        nMaxFile: file.len() as u32,
        lpstrTitle: title.as_ptr(),
        Flags: OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_HIDEREADONLY
            | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    let ok = unsafe { GetOpenFileNameW(&mut dialog) };
    if ok == 0 {
        return None;
    }
    let end = file
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(file.len());
    let path = String::from_utf16_lossy(&file[..end]);
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

fn guid_for(key: &str) -> u128 {
    if key == "single" {
        return TRAY_GUID;
    }
    let mut hash = TRAY_GUID ^ 0x9e37_79b9_7f4a_7c15;
    for byte in key.as_bytes() {
        hash ^= u128::from(*byte);
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

fn pump_messages() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            if msg.message == WM_QUIT {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn wait_for_messages(timeout_ms: u32) {
    unsafe {
        MsgWaitForMultipleObjects(0, ptr::null(), 0, timeout_ms, QS_ALLINPUT);
    }
}
