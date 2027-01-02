//! Huerig: tray icon, per-display profiles, ramp check, and WCS association.

#![windows_subsystem = "windows"]

mod choice;
mod displays;
mod hover;
mod icc;
mod icons;
mod locale;
mod notify;
mod phonebox;
mod startup;
mod ui;
mod watch;
mod wcs;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::Duration;
use std::time::Instant;

use displays::{AdvancedColor, DisplayStatus, RampVerdict};
use eframe::egui;
use icc::{ProfileInfo, load_profile};
use icons::{Pictures, TrayTone};
use locale::TrayMode;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, Rect, TrayIcon, TrayIconBuilder, TrayIconEvent};
use ui::{TrayFact, paint_settings};
use watch::{Mark, Status as WatchStatus, Tone};
use wcs::{Association, DefaultProfile};
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, SetLastError};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, QS_ALLINPUT, SW_SHOWNORMAL, TranslateMessage, WM_QUIT,
};

const TRAY_GUID: u128 = 0x4c1e_8a7b_9d32_4f6e_a1c0_7b5e_2d9f_1846;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = wcs::cli(&args) {
        std::process::exit(code);
    }
    if !claim_single_instance() {
        std::process::exit(0);
    }

    enable_dpi_awareness();
    notify::start();
    let mut runtime = Runtime::new();
    if runtime.settings_unreadable.is_none() {
        let _ = startup::sync_run_at_startup(runtime.settings.run_at_startup);
    }
    runtime.reload_displays(true);
    runtime.run_watch();
    runtime.next_ramp = Instant::now() + runtime.watch_wait();
    runtime.sync_trays();
    runtime.push_phonebox();
    if runtime.tray_error.is_some() {
        runtime.open_window = true;
    }

    loop {
        if runtime.quit {
            runtime.shutdown();
        }
        if runtime.open_settings {
            runtime.open_settings = false;
            if let Err(error) = run_settings(&mut runtime) {
                runtime.tray_error = Some(error.to_string());
            }
            runtime.settings_open = false;
            runtime.sync_trays();
            continue;
        }
        if runtime.open_window {
            runtime.open_window = false;
            if let Err(error) = run_window(&mut runtime) {
                runtime.tray_error = Some(error.to_string());
            }
            runtime.window_open = false;
            runtime.clear_note();
            runtime.sync_trays();
            continue;
        }
        if runtime.open_identify {
            runtime.open_identify = false;
            if let Err(error) = run_identify(&mut runtime) {
                runtime.tray_error = Some(error.to_string());
            }
            runtime.identify_until = None;
            runtime.sync_trays();
            continue;
        }
        if pump_messages() {
            runtime.quit = true;
        }
        if hover::is_fading() {
            hover::tick_fade();
        }
        runtime.poll_tray();
        runtime.poll_menu(None);
        runtime.poll_notify(None);
        runtime.tick_background();
        wait_for_messages(runtime.idle_wait_ms());
    }
}

struct TraySlot {
    key: String,
    icon: TrayIcon,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct KeptRamp {
    key: String,
    gdi: String,
    curve: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

struct Runtime {
    trays: Vec<TraySlot>,
    pictures: Option<Pictures>,
    show_id: MenuId,
    identify_id: MenuId,
    settings_id: MenuId,
    display_config_id: MenuId,
    quit_id: MenuId,
    menu_key: String,
    menu_stamps: HashMap<String, String>,
    hover_key: Option<String>,
    hover_rect: Option<(i32, i32, i32, i32)>,
    hover_since: Option<Instant>,
    hover_hold: bool,
    tray_error: Option<String>,
    displays: Option<Result<Vec<BoundDisplay>, String>>,
    refresh_displays: bool,
    note: Option<Note>,
    note_until: Option<Instant>,
    job: Option<Job>,
    watch: WatchStatus,
    next_ramp: Instant,
    next_wcs: Instant,
    window_open: bool,
    open_window: bool,
    quit: bool,
    visual_tests: HashMap<String, displays::VisualTest>,
    visual_restore: HashSet<String>,
    eight_bit_kept: HashSet<KeptRamp>,
    linear_backup: HashMap<String, [[u16; 256]; 3]>,
    linear_applied: HashSet<String>,
    profile_stamps: HashMap<String, FileStamp>,
    watch_block: Option<String>,
    ramp_alerts: watch::RampAlerts,
    settings: locale::Settings,
    settings_unreadable: Option<String>,
    settings_error: Option<String>,
    tray_looks: HashMap<String, (String, TrayTone)>,
    tray_rebuild_failed: Option<Vec<String>>,
    settings_open: bool,
    name_drafts: HashMap<String, String>,
    lang_draft: locale::Lang,
    exceptions_draft: String,
    run_at_startup_draft: bool,
    tray_mode_draft: TrayMode,
    tray_icons_draft: HashMap<String, bool>,
    watch_seconds_draft: String,
    phonebox_push_draft: bool,
    phonebox_url_draft: String,
    phonebox_verbose_green_draft: bool,
    phonebox_verbose_yellow_draft: bool,
    phonebox_verbose_red_draft: bool,
    tray_notifications_draft: bool,
    tray_notify_failed_draft: bool,
    tray_notify_fight_draft: bool,
    phonebox: phonebox::Pusher,
    identify_until: Option<Instant>,
    fit_window: u8,
    open_settings: bool,
    open_identify: bool,
    settings_only: bool,
}

use ui::{BoundDisplay, Note};

enum RampToast {
    Failed,
    Fight,
}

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
        let loaded = locale::load_settings_checked();
        Self {
            trays: Vec::new(),
            pictures,
            show_id: MenuId::new("open"),
            identify_id: MenuId::new("identify"),
            settings_id: MenuId::new("settings"),
            display_config_id: MenuId::new("display-config"),
            quit_id: MenuId::new("quit"),
            menu_key: "single".to_string(),
            menu_stamps: HashMap::new(),
            hover_key: None,
            hover_rect: None,
            hover_since: None,
            hover_hold: false,
            tray_error: None,
            displays: None,
            refresh_displays: false,
            note: None,
            note_until: None,
            job: None,
            watch: watch::unchecked(),
            next_ramp: Instant::now(),
            next_wcs: Instant::now() + Duration::from_secs(60),
            window_open: false,
            open_window: false,
            quit: false,
            visual_tests: HashMap::new(),
            visual_restore: HashSet::new(),
            eight_bit_kept: HashSet::new(),
            linear_backup: HashMap::new(),
            linear_applied: HashSet::new(),
            profile_stamps: HashMap::new(),
            watch_block: None,
            ramp_alerts: watch::RampAlerts::default(),
            settings: loaded.settings,
            settings_unreadable: loaded.unreadable,
            settings_error: None,
            tray_looks: HashMap::new(),
            tray_rebuild_failed: None,
            settings_open: false,
            name_drafts: HashMap::new(),
            lang_draft: locale::Lang::En,
            exceptions_draft: String::new(),
            run_at_startup_draft: false,
            tray_mode_draft: TrayMode::Single,
            tray_icons_draft: HashMap::new(),
            watch_seconds_draft: "5".to_string(),
            phonebox_push_draft: false,
            phonebox_url_draft: locale::Settings::first_run().phonebox_url(),
            phonebox_verbose_green_draft: false,
            phonebox_verbose_yellow_draft: true,
            phonebox_verbose_red_draft: true,
            tray_notifications_draft: true,
            tray_notify_failed_draft: true,
            tray_notify_fight_draft: true,
            phonebox: phonebox::Pusher::start(),
            identify_until: None,
            fit_window: 0,
            open_settings: false,
            open_identify: false,
            settings_only: false,
        }
    }

    fn shutdown(&mut self) -> ! {
        hover::hide();
        for _ in 0..3 {
            self.restore_visual_tests();
            if self.visual_tests.is_empty() && self.visual_restore.is_empty() {
                break;
            }
        }
        if !self.linear_reset_running() {
            let listed = match self.displays.as_ref() {
                Some(Ok(displays)) => displays
                    .iter()
                    .map(|display| display.status.listed.clone())
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            };
            let mut errors = Vec::new();
            let mut wrote = 0usize;
            self.restore_after_linear(&listed, watch::Order::Restore, &mut errors, &mut wrote);
        }
        self.phonebox
            .shutdown(self.settings.phonebox_push, &self.settings.phonebox_url());
        notify::shutdown();
        self.trays.clear();
        std::process::exit(0);
    }

    fn idle_wait_ms(&self) -> u32 {
        if hover::is_fading() {
            15
        } else if self.hover_key.is_some() || self.hover_rect.is_some() {
            200
        } else {
            500
        }
    }

    fn ignored(&self, device_key: &str) -> bool {
        self.settings.display_ignored(device_key)
    }

    fn linear_reset_running(&self) -> bool {
        let rules = watch::rules_from_lines(&self.settings.exceptions);
        let Ok(names) = watch::process_names() else {
            return false;
        };
        let madvr = if watch::madvr_watch_enabled(&rules) {
            watch::madvr_window_open()
        } else {
            watch::MadvrWindow::Closed
        };
        watch::order_of(&watch::matching(&names, madvr, &rules)) == watch::Order::Linear
    }

    fn watch_wait(&self) -> Duration {
        Duration::from_secs(self.settings.watch_seconds())
    }

    fn remember_note(&mut self, note: Note) {
        if note.text.is_empty() {
            self.clear_note();
            return;
        }
        let fade = !note.bad;
        self.note = Some(note);
        self.note_until = if fade && self.window_open {
            Some(Instant::now() + Duration::from_secs(5))
        } else {
            None
        };
    }

    fn arm_note_timeout(&mut self) {
        if self.window_open
            && self
                .note
                .as_ref()
                .is_some_and(|note| !note.bad && !note.text.is_empty())
            && self.note_until.is_none()
        {
            self.note_until = Some(Instant::now() + Duration::from_secs(5));
        }
    }

    fn expire_note(&mut self) {
        if self.note_until.is_some_and(|until| Instant::now() >= until) {
            self.clear_note();
        }
    }

    fn clear_note(&mut self) {
        self.note = None;
        self.note_until = None;
    }

    fn note_repaint_wait(&self, fallback_ms: u64) -> Duration {
        let fallback = Duration::from_millis(fallback_ms);
        let Some(until) = self.note_until else {
            return fallback;
        };
        until
            .saturating_duration_since(Instant::now())
            .min(fallback)
    }

    fn poll_notify(&mut self, ctx: Option<&egui::Context>) {
        if !notify::poll_click() {
            return;
        }
        if self.window_open || self.settings_only {
            if let Some(ctx) = ctx {
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        } else {
            self.open_window = true;
        }
    }

    fn tick_background(&mut self) {
        if let Some(job) = self.job.take() {
            let note = self.run_job(job);
            self.remember_note(note);
            self.refresh_displays = true;
        }
        if self.refresh_displays {
            self.refresh_displays = false;
            self.reload_displays(true);
            self.next_wcs = Instant::now() + Duration::from_secs(60);
            self.run_watch();
            self.next_ramp = Instant::now() + self.watch_wait();
        } else if self.next_ramp <= Instant::now() {
            self.next_ramp = Instant::now() + self.watch_wait();
            self.run_watch();
        }
        if self.next_wcs <= Instant::now() {
            if displays_need_reload(&self.displays) {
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
        self.push_phonebox();
    }

    fn start_identify(&mut self, ctx: Option<&egui::Context>) {
        self.clear_hover();
        self.identify_until = Some(Instant::now() + Duration::from_secs(7));
        if let Some(ctx) = ctx {
            ctx.request_repaint();
        } else {
            self.open_identify = true;
        }
    }

    fn poll_menu(&mut self, ctx: Option<&egui::Context>) {
        let receiver = MenuEvent::receiver();
        while let Ok(event) = receiver.try_recv() {
            if event.id == self.show_id {
                self.refresh_displays = true;
                self.clear_hover();
                if self.window_open {
                    if let Some(ctx) = ctx {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                } else {
                    self.open_window = true;
                    if self.settings_only
                        && let Some(ctx) = ctx
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            } else if event.id == self.identify_id {
                self.start_identify(ctx);
            } else if event.id == self.settings_id {
                self.clear_hover();
                self.fill_settings_drafts();
                if self.window_open || self.settings_only {
                    self.settings_open = true;
                    if let Some(ctx) = ctx {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                } else {
                    self.open_settings = true;
                }
            } else if let Some(key) = load_key_of(&event.id) {
                self.clear_hover();
                self.load_from_menu(&key);
            } else if event.id == self.display_config_id {
                self.clear_hover();
                open_windows_display_settings();
            } else if event.id == self.quit_id {
                self.quit = true;
                self.clear_hover();
                if let Some(ctx) = ctx {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    self.shutdown();
                }
            }
        }
    }

    fn poll_tray(&mut self) {
        let receiver = TrayIconEvent::receiver();
        while let Ok(event) = receiver.try_recv() {
            match event {
                TrayIconEvent::Click {
                    id, rect, button, ..
                } => {
                    if button == MouseButton::Right {
                        self.menu_key = id.as_ref().to_string();
                    }
                    self.hold_hover(tray_place(rect));
                }
                TrayIconEvent::DoubleClick {
                    id, rect, button, ..
                } => {
                    if button == MouseButton::Right {
                        self.menu_key = id.as_ref().to_string();
                    }
                    self.hold_hover(tray_place(rect));
                }
                TrayIconEvent::Enter { id, rect, .. } | TrayIconEvent::Move { id, rect, .. } => {
                    let key = id.as_ref().to_string();
                    let place = tray_place(rect);
                    if self.hover_hold {
                        self.hover_rect = Some(place);
                        if !hover::cursor_in(place) {
                            self.hover_hold = false;
                            self.clear_hover();
                        }
                        continue;
                    }
                    if self.hover_key.as_deref() != Some(key.as_str()) {
                        self.hover_since = Some(Instant::now());
                        hover::hide();
                    }
                    self.hover_key = Some(key);
                    self.hover_rect = Some(place);
                }
                TrayIconEvent::Leave { .. } => {
                    self.hover_hold = false;
                    self.clear_hover();
                }
                _ => {}
            }
        }
        self.tick_hover();
    }

    fn tick_hover(&mut self) {
        let Some(place) = self.hover_rect else {
            return;
        };
        if !hover::cursor_in(place) {
            self.hover_hold = false;
            self.clear_hover();
            return;
        }
        if hover::button_down() {
            self.hold_hover(place);
            return;
        }
        if self.hover_hold {
            return;
        }
        let Some(since) = self.hover_since else {
            return;
        };
        if Instant::now() < since + Duration::from_millis(500) {
            return;
        }
        if let Some(key) = self.hover_key.clone() {
            hover::show(self.tray_facts(&key), place.0, place.1, place.2, place.3);
        }
    }

    fn hold_hover(&mut self, place: (i32, i32, i32, i32)) {
        self.hover_hold = true;
        self.hover_key = None;
        self.hover_since = None;
        self.hover_rect = Some(place);
        hover::hide();
    }

    fn clear_hover(&mut self) {
        self.hover_hold = false;
        self.hover_key = None;
        self.hover_rect = None;
        self.hover_since = None;
        hover::hide();
    }

    fn tray_facts(&self, key: &str) -> Vec<TrayFact> {
        let lang = self.settings.lang();
        match self.displays.as_ref() {
            Some(Ok(displays)) if displays.is_empty() => vec![TrayFact {
                name: "Huerig".to_string(),
                mode: String::new(),
                status: locale::text(lang, "No attached display.").to_string(),
                tone: ui::StatusTone::Warn,
            }],
            Some(Ok(displays)) => {
                let mut facts = Vec::new();
                if let Some(error) = &self.settings_unreadable {
                    facts.push(TrayFact {
                        name: "Huerig".to_string(),
                        mode: String::new(),
                        status: format!(
                            "{} {}",
                            locale::text(
                                lang,
                                "Settings could not be read. Saving will replace the damaged file."
                            ),
                            locale::say(lang, error)
                        ),
                        tone: ui::StatusTone::Bad,
                    });
                }
                facts.extend(
                    displays
                        .iter()
                        .filter(|display| {
                            !self.ignored(&display.status.listed.device_key)
                                && (key == "single" || display.status.listed.device_key == key)
                        })
                        .map(|display| {
                            ui::tray_fact(
                                display,
                                &self.settings.names,
                                self.visual_tests
                                    .get(&display.status.listed.device_key)
                                    .copied(),
                                lang,
                            )
                        }),
                );
                facts
            }
            Some(Err(error)) => vec![TrayFact {
                name: "Huerig".to_string(),
                mode: String::new(),
                status: locale::say(lang, error),
                tone: ui::StatusTone::Bad,
            }],
            None => vec![TrayFact {
                name: "Huerig".to_string(),
                mode: String::new(),
                status: locale::text(lang, "Displays load with the window.").to_string(),
                tone: ui::StatusTone::Warn,
            }],
        }
    }

    fn load_enabled(&self, key: &str) -> bool {
        let Some(Ok(displays)) = self.displays.as_ref() else {
            return false;
        };
        displays.iter().any(|display| {
            !self.ignored(&display.status.listed.device_key)
                && (key == "single" || display.status.listed.device_key == key)
                && display
                    .profile
                    .as_ref()
                    .and_then(|profile| profile.as_ref().ok())
                    .is_some_and(|info| displays::expected_ramp(&info.vcgt).is_ok())
                && !displays::hdr_blocks_writes(display.status.advanced_color)
        })
    }

    fn load_from_menu(&mut self, key: &str) {
        let targets: Vec<(String, String)> = match self.displays.as_ref() {
            Some(Ok(displays)) => displays
                .iter()
                .filter(|display| {
                    !self.ignored(&display.status.listed.device_key)
                        && (key == "single" || display.status.listed.device_key == key)
                        && display
                            .profile
                            .as_ref()
                            .and_then(|profile| profile.as_ref().ok())
                            .is_some_and(|info| displays::expected_ramp(&info.vcgt).is_ok())
                        && !displays::hdr_blocks_writes(display.status.advanced_color)
                })
                .map(|display| {
                    (
                        display.status.listed.gdi_device.clone(),
                        display.status.listed.device_key.clone(),
                    )
                })
                .collect(),
            _ => Vec::new(),
        };
        let shared = key == "single";
        let mut notes = Vec::new();
        for (gdi, device_key) in targets {
            if !self.binding_still_holds(&device_key, &gdi) {
                notes.push(note(
                    &gdi,
                    "the display changed, calibration was not written",
                    true,
                ));
                continue;
            }
            notes.push(self.run_job(Job::Ramp { gdi, device_key }));
        }
        if let Some(note) = if shared {
            combined_shared_load(&notes)
        } else {
            notes.into_iter().next()
        } {
            self.remember_note(note);
        }
        self.refresh_displays = true;
    }

    fn wanted_tray_keys(&self) -> Vec<String> {
        if self.settings.tray_mode == TrayMode::PerDisplay
            && let Some(Ok(displays)) = self.displays.as_ref()
        {
            let keys: Vec<String> = displays
                .iter()
                .filter(|display| {
                    !self.ignored(&display.status.listed.device_key)
                        && self
                            .settings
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
            if self.tray_rebuild_failed.as_ref() == Some(&wanted) {
                self.refresh_tray_look();
                return;
            }
            match self.build_trays(&wanted) {
                Ok(trays) => {
                    self.trays = trays;
                    self.menu_stamps.clear();
                    self.tray_looks.clear();
                    self.tray_error = None;
                    self.tray_rebuild_failed = None;
                }
                Err(error) => {
                    self.tray_error = Some(error);
                    self.tray_rebuild_failed = Some(wanted);
                    if !self.window_open && self.trays.is_empty() {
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
            let rgba = self.tray_picture(pictures, key)?;
            let icon =
                Icon::from_rgba(rgba.2, rgba.0, rgba.1).map_err(|error| error.to_string())?;
            let tray = match TrayIconBuilder::new()
                .with_id(key)
                .with_menu(Box::new(self.tray_menu(key)?))
                .with_icon(icon.clone())
                .with_tooltip("")
                .with_menu_on_left_click(false)
                .with_menu_on_right_click(true)
                .with_guid(guid_for(key))
                .build()
            {
                Ok(tray) => tray,
                Err(_) => TrayIconBuilder::new()
                    .with_id(key)
                    .with_menu(Box::new(self.tray_menu(key)?))
                    .with_icon(icon)
                    .with_tooltip("")
                    .with_menu_on_left_click(false)
                    .with_menu_on_right_click(true)
                    .build()
                    .map_err(|error| error.to_string())?,
            };
            trays.push(TraySlot {
                key: key.clone(),
                icon: tray,
            });
        }
        Ok(trays)
    }

    fn tray_menu(&self, key: &str) -> Result<Menu, String> {
        let lang = self.settings.lang();
        let menu = Menu::new();
        for (index, fact) in self.tray_facts(key).into_iter().enumerate() {
            if index > 0 {
                menu.append(&PredefinedMenuItem::separator())
                    .map_err(|error| error.to_string())?;
            }
            append_info(&menu, format!("info:{key}:{index}:name"), &fact.name)?;
            if !fact.mode.is_empty() {
                append_info(&menu, format!("info:{key}:{index}:mode"), &fact.mode)?;
            }
            append_info(&menu, format!("info:{key}:{index}:status"), &fact.status)?;
        }
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|error| error.to_string())?;
        menu.append(&MenuItem::with_id(
            MenuId::new(format!("load:{key}")),
            locale::text(lang, "Load calibration"),
            self.load_enabled(key),
            None,
        ))
        .map_err(|error| error.to_string())?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|error| error.to_string())?;
        menu.append(&MenuItem::with_id(
            self.show_id.clone(),
            locale::text(lang, "Open Huerig"),
            true,
            None,
        ))
        .map_err(|error| error.to_string())?;
        menu.append(&MenuItem::with_id(
            self.identify_id.clone(),
            locale::text(lang, "Identify"),
            true,
            None,
        ))
        .map_err(|error| error.to_string())?;
        menu.append(&MenuItem::with_id(
            self.settings_id.clone(),
            locale::text(lang, "Settings"),
            true,
            None,
        ))
        .map_err(|error| error.to_string())?;
        menu.append(&MenuItem::with_id(
            self.display_config_id.clone(),
            locale::text(lang, "Open Windows display config"),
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

    fn menu_stamp(&self, key: &str) -> String {
        let mut stamp = format!("{}|{}|", self.settings.language, self.load_enabled(key));
        for fact in self.tray_facts(key) {
            stamp.push_str(&fact.name);
            stamp.push('|');
            stamp.push_str(&fact.mode);
            stamp.push('|');
            stamp.push_str(&fact.status);
            stamp.push('\n');
        }
        stamp
    }

    fn refresh_tray_menus(&mut self) {
        let keys: Vec<String> = self.trays.iter().map(|slot| slot.key.clone()).collect();
        for key in keys {
            let stamp = self.menu_stamp(&key);
            if self.menu_stamps.get(&key) == Some(&stamp) {
                continue;
            }
            let Ok(menu) = self.tray_menu(&key) else {
                continue;
            };
            if let Some(slot) = self.trays.iter().find(|slot| slot.key == key) {
                slot.icon.set_menu(Some(Box::new(menu)));
                self.menu_stamps.insert(key, stamp);
            }
        }
    }

    fn refresh_tray_look(&mut self) {
        if self.pictures.is_none() {
            return;
        }
        let keys: Vec<String> = self.trays.iter().map(|slot| slot.key.clone()).collect();
        let mut updates = Vec::new();
        for key in keys {
            let number = if key == "single" {
                String::new()
            } else {
                self.display_by_key(&key)
                    .map(|display| icons::display_number(&display.status.listed.gdi_device))
                    .unwrap_or_else(|| "?".to_string())
            };
            let tone = if key == "single" {
                self.single_tone()
            } else {
                self.display_by_key(&key)
                    .map(|display| self.display_tone(display))
                    .unwrap_or(TrayTone::Bad)
            };
            if self.tray_looks.get(&key) == Some(&(number.clone(), tone)) {
                continue;
            }
            let Some(pictures) = self.pictures.as_ref() else {
                return;
            };
            let Ok(rgba) = self.tray_picture(pictures, &key) else {
                continue;
            };
            updates.push((key, number, tone, rgba));
        }
        for (key, number, tone, rgba) in updates {
            let Ok(icon) = Icon::from_rgba(rgba.2, rgba.0, rgba.1) else {
                continue;
            };
            let Some(slot) = self.trays.iter().find(|slot| slot.key == key) else {
                continue;
            };
            if slot.icon.set_icon(Some(icon)).is_ok() {
                self.tray_looks.insert(key, (number, tone));
            } else {
                self.tray_looks.remove(&key);
            }
        }
        self.refresh_tray_menus();
    }

    fn tray_picture(&self, pictures: &Pictures, key: &str) -> Result<(u32, u32, Vec<u8>), String> {
        if key == "single" {
            pictures.single_tray(self.single_tone())
        } else {
            let display = self.display_by_key(key);
            let number = display
                .map(|display| icons::display_number(&display.status.listed.gdi_device))
                .unwrap_or_else(|| "?".to_string());
            let tone = display
                .map(|display| self.display_tone(display))
                .unwrap_or(TrayTone::Bad);
            pictures.display_tray(&number, tone)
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
        let keys: Vec<String> = self
            .visual_tests
            .keys()
            .chain(self.visual_restore.iter())
            .cloned()
            .collect();
        for key in keys {
            self.visual_restore.insert(key.clone());
            let _ = self.restore_one_visual(&key);
        }
    }

    fn restore_one_visual(&mut self, key: &str) -> Result<bool, String> {
        let Some(gdi) = self.gdi_for(key) else {
            return Err("the display changed, calibration was not written".to_string());
        };
        if !self.binding_still_holds(key, &gdi) {
            return Err("the display changed, calibration was not written".to_string());
        }
        if self.hdr_blocks(key) {
            self.visual_tests.remove(key);
            self.visual_restore.remove(key);
            return Ok(false);
        }
        let Some(vcgt) = self.profile_for(key).map(|info| info.vcgt.clone()) else {
            return Err("The profile for this display is not loaded.".to_string());
        };
        self.forget_kept(key);
        match displays::apply_ramp_kept(&gdi, &vcgt, false) {
            Ok(applied) => {
                self.remember_curve(&key, &gdi, &vcgt, &applied.verdict);
                self.visual_tests.remove(key);
                self.visual_restore.remove(key);
                Ok(applied.write == displays::RampWrite::Written)
            }
            Err(error) => Err(error),
        }
    }

    fn binding_still_holds(&self, device_key: &str, gdi: &str) -> bool {
        let Ok(listed) = displays::list_displays() else {
            return false;
        };
        listed.iter().any(|display| {
            display.device_key == device_key
                && display.gdi_device == gdi
                && !display.device_key.is_empty()
                && listed
                    .iter()
                    .filter(|other| other.device_key == device_key)
                    .count()
                    == 1
        })
    }

    fn hdr_blocks(&self, device_key: &str) -> bool {
        self.display_by_key(device_key)
            .is_some_and(|display| displays::hdr_blocks_writes(display.status.advanced_color))
    }

    fn auto_blocked(&self, device_key: &str) -> bool {
        self.display_by_key(device_key)
            .is_some_and(|display| displays::auto_writes_blocked(display.status.advanced_color))
    }

    fn forget_kept(&mut self, device_key: &str) {
        self.eight_bit_kept.retain(|kept| kept.key != device_key);
    }

    fn kept_curve(&self, key: &str, gdi: &str, curve: u64) -> bool {
        self.eight_bit_kept.contains(&KeptRamp {
            key: key.to_string(),
            gdi: gdi.to_string(),
            curve,
        })
    }

    fn remember_curve(&mut self, key: &str, gdi: &str, vcgt: &icc::Vcgt, verdict: &RampVerdict) {
        let Ok(ramp) = displays::expected_ramp(vcgt) else {
            return;
        };
        self.remember_token(key, gdi, displays::curve_token(&ramp), verdict);
    }

    fn remember_token(&mut self, key: &str, gdi: &str, curve: u64, verdict: &RampVerdict) {
        let kept = KeptRamp {
            key: key.to_string(),
            gdi: gdi.to_string(),
            curve,
        };
        match verdict {
            RampVerdict::MatchQuantized { .. } => {
                self.eight_bit_kept.insert(kept);
            }
            RampVerdict::Match | RampVerdict::Mismatch { .. } => {
                self.eight_bit_kept.remove(&kept);
            }
            _ => {}
        }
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
        let device_key = match &job {
            Job::Ramp { device_key, .. }
            | Job::Assign { device_key, .. }
            | Job::Pick { device_key, .. }
            | Job::Visual { device_key, .. } => device_key.clone(),
        };
        if self.ignored(&device_key) {
            let gdi = match &job {
                Job::Ramp { gdi, .. }
                | Job::Assign { gdi, .. }
                | Job::Pick { gdi, .. }
                | Job::Visual { gdi, .. } => gdi.clone(),
            };
            return note(&gdi, "This display is ignored.", true);
        }
        match job {
            Job::Pick { gdi, device_key } => match pick_profile_file(self.settings.lang()) {
                PickResult::Cancelled => note(&gdi, "profile choice was cancelled", false),
                PickResult::Failed(error) => note(&gdi, &error, true),
                PickResult::Path(path) => match load_profile(&path) {
                    Ok(_) => {
                        if let Err(error) =
                            self.save_profile_choice(&device_key, &path.display().to_string())
                        {
                            return note(&gdi, &error, true);
                        }
                        self.reload_displays(true);
                        note(
                            &gdi,
                            "profile selected, assignment does not change by itself",
                            false,
                        )
                    }
                    Err(error) => note(&gdi, &error, true),
                },
            },
            Job::Visual {
                gdi,
                device_key,
                test,
            } => {
                if !self.binding_still_holds(&device_key, &gdi) {
                    return note(
                        &gdi,
                        "the display changed, calibration was not written",
                        true,
                    );
                }
                if self.hdr_blocks(&device_key) {
                    return note(&gdi, "HDR is on, the ramp is not written.", true);
                }
                if let Some(block) = &self.watch_block {
                    return note(&gdi, &format!("the test cannot start, {block}"), true);
                }
                let Some(vcgt) = self.profile_for(&device_key).map(|info| info.vcgt.clone()) else {
                    return note(&gdi, "The profile for this display is not loaded.", true);
                };
                if displays::expected_ramp(&vcgt).is_err() {
                    return note(
                        &gdi,
                        "The profile has no 256-point calibration table.",
                        true,
                    );
                }
                if self.visual_tests.contains_key(&device_key)
                    || self.visual_restore.contains(&device_key)
                {
                    self.visual_restore.insert(device_key.clone());
                    return match self.restore_one_visual(&device_key) {
                        Ok(_) => note(&gdi, "", false),
                        Err(error) => note(&gdi, &error, true),
                    };
                }
                match displays::apply_visual_kept(&gdi, test, &vcgt, false) {
                    Ok(applied) => {
                        if let Ok(ramp) = displays::visual_ramp(test, &vcgt) {
                            self.remember_token(
                                &device_key,
                                &gdi,
                                displays::curve_token(&ramp),
                                &applied.verdict,
                            );
                        }
                        self.visual_tests.insert(device_key, test);
                        note(&gdi, "", false)
                    }
                    Err(error) => note(&gdi, &error, true),
                }
            }
            Job::Ramp { gdi, device_key } => {
                if !self.binding_still_holds(&device_key, &gdi) {
                    return note(
                        &gdi,
                        "the display changed, calibration was not written",
                        true,
                    );
                }
                if self.hdr_blocks(&device_key) {
                    return note(&gdi, "HDR is on, the ramp is not written.", true);
                }
                self.visual_restore.insert(device_key.clone());
                let Some(vcgt) = self.profile_for(&device_key).map(|info| info.vcgt.clone()) else {
                    return note(&gdi, "The profile for this display is not loaded.", true);
                };
                if displays::expected_ramp(&vcgt).is_err() {
                    return note(
                        &gdi,
                        "The profile has no 256-point calibration table.",
                        true,
                    );
                }
                self.forget_kept(&device_key);
                match displays::apply_ramp_kept(&gdi, &vcgt, false) {
                    Ok(applied) => {
                        self.remember_curve(&device_key, &gdi, &vcgt, &applied.verdict);
                        self.visual_tests.remove(&device_key);
                        self.visual_restore.remove(&device_key);
                        note(&gdi, applied.write.label(), false)
                    }
                    Err(error) => note(&gdi, &error, true),
                }
            }
            Job::Assign { gdi, device_key } => {
                if !self.binding_still_holds(&device_key, &gdi) {
                    return note(
                        &gdi,
                        "the display changed, calibration was not written",
                        true,
                    );
                }
                let Some(path) = self.path_for(&device_key) else {
                    return note(&gdi, "The profile for this display is not loaded.", true);
                };
                let report =
                    wcs_child(&["--wcs-assign".to_string(), device_key.clone(), path.clone()]);
                let report = match report {
                    Err(error) => {
                        let again =
                            wcs_child(&["--wcs-query".to_string(), device_key.clone(), path]);
                        match again {
                            Ok(wcs::Report::Association(Association::Same { .. })) => {
                                Ok(wcs::Report::Association(Association::Same {
                                    path: String::new(),
                                }))
                            }
                            _ => Err(error),
                        }
                    }
                    other => other,
                };
                match report {
                    Ok(wcs::Report::Association(Association::Same { .. })) => {
                        self.visual_restore.insert(device_key.clone());
                        self.forget_kept(&device_key);
                        let ramp = match self.profile_for(&device_key).map(|info| info.vcgt.clone())
                        {
                            Some(vcgt) if displays::expected_ramp(&vcgt).is_ok() => {
                                if self.hdr_blocks(&device_key) {
                                    "HDR is on, the ramp is not written.".to_string()
                                } else {
                                    match displays::apply_ramp_kept(&gdi, &vcgt, false) {
                                        Ok(applied) => {
                                            self.remember_curve(
                                                &device_key,
                                                &gdi,
                                                &vcgt,
                                                &applied.verdict,
                                            );
                                            self.visual_tests.remove(&device_key);
                                            self.visual_restore.remove(&device_key);
                                            applied.write.label().to_string()
                                        }
                                        Err(error) => error,
                                    }
                                }
                            }
                            Some(_) => {
                                "The profile has no 256-point calibration table.".to_string()
                            }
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
                self.watch_block = Some(error.clone());
                self.watch = watch::Status {
                    text: error,
                    tone: Tone::Bad,
                    mark: watch::Mark::Error,
                };
                return;
            }
        };
        let madvr = if watch::madvr_watch_enabled(&rules) {
            watch::madvr_window_open()
        } else {
            watch::MadvrWindow::Closed
        };
        let blocked = watch::matching(&names, madvr, &rules);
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
        if displays_need_reload(&self.displays) {
            self.reload_displays(false);
        }
        if matches!(self.displays, Some(Err(_))) {
            let error = match self.displays.as_ref() {
                Some(Err(error)) => error.clone(),
                _ => "cannot list displays".to_string(),
            };
            self.watch = watch::Status {
                text: error,
                tone: Tone::Bad,
                mark: watch::Mark::Error,
            };
            return;
        }
        let mut displays = match displays::list_displays() {
            Ok(displays) => displays,
            Err(error) => {
                self.displays = Some(Err(error.clone()));
                self.watch = watch::Status {
                    text: error,
                    tone: Tone::Bad,
                    mark: watch::Mark::Error,
                };
                return;
            }
        };
        let mut ramps_ready = false;
        if self.topology_changed(&displays) {
            self.reload_displays(false);
            displays = match self.displays.as_ref() {
                Some(Ok(bound)) => bound
                    .iter()
                    .map(|display| display.status.listed.clone())
                    .collect(),
                Some(Err(error)) => {
                    self.watch = watch::Status {
                        text: error.clone(),
                        tone: Tone::Bad,
                        mark: watch::Mark::Error,
                    };
                    return;
                }
                None => Vec::new(),
            };
            ramps_ready = true;
        }
        if self.next_wcs <= Instant::now() {
            self.refresh_associations();
            ramps_ready = true;
        }
        let ramps_read = !ramps_ready;
        if ramps_read {
            self.refresh_ramps_from(displays.clone());
        }
        self.ramp_alerts
            .retain_attached(displays.iter().map(|display| display.device_key.as_str()));
        if matches!(self.displays, Some(Err(_))) {
            let error = match self.displays.as_ref() {
                Some(Err(error)) => error.clone(),
                _ => "cannot list displays".to_string(),
            };
            self.watch = watch::Status {
                text: error,
                tone: Tone::Bad,
                mark: watch::Mark::Error,
            };
            return;
        }
        let mut wrote = 0usize;
        let mut errors = Vec::new();
        let mut watched = 0usize;
        let mut skipped = 0usize;
        let order = watch::order_of(&blocked);
        match order {
            watch::Order::Leave => {
                self.restore_after_linear(&displays, order, &mut errors, &mut wrote);
            }
            watch::Order::Restore => {
                self.restore_after_linear(&displays, order, &mut errors, &mut wrote);
                for display in &displays {
                    if self.ignored(&display.device_key) {
                        self.ramp_alerts.clear(&display.device_key);
                        continue;
                    }
                    if !usable_key(&displays, &display.device_key) {
                        skipped += 1;
                        errors.push(format!(
                            "{}: display identity is missing or not unique",
                            display.gdi_device
                        ));
                        continue;
                    }
                    if self.hdr_blocks(&display.device_key) {
                        self.ramp_alerts.clear(&display.device_key);
                        self.visual_tests.remove(&display.device_key);
                        self.visual_restore.remove(&display.device_key);
                        continue;
                    }
                    if self.auto_blocked(&display.device_key) {
                        continue;
                    }
                    if self.visual_restore.contains(&display.device_key) {
                        watched += 1;
                        match self.restore_one_visual(&display.device_key) {
                            Ok(true) => wrote += 1,
                            Ok(false) => {}
                            Err(message) => errors.push(message),
                        }
                        continue;
                    }
                    if let Some(test) = self.visual_tests.get(&display.device_key).copied() {
                        watched += 1;
                        if let Some(info) = self.profile_for(&display.device_key) {
                            let curve = displays::visual_ramp(test, &info.vcgt)
                                .ok()
                                .map(|ramp| displays::curve_token(&ramp))
                                .unwrap_or(0);
                            let kept =
                                self.kept_curve(&display.device_key, &display.gdi_device, curve);
                            match displays::apply_visual_kept(
                                &display.gdi_device,
                                test,
                                &info.vcgt,
                                kept,
                            ) {
                                Ok(applied) => {
                                    if applied.write == displays::RampWrite::Written {
                                        wrote += 1;
                                    }
                                    self.remember_token(
                                        &display.device_key,
                                        &display.gdi_device,
                                        curve,
                                        &applied.verdict,
                                    );
                                }
                                Err(message) => errors.push(message),
                            }
                        } else {
                            errors.push("The profile for this display is not loaded.".to_string());
                        }
                        continue;
                    }
                    if self.windows_source_stale(&display.device_key) {
                        self.refresh_one_association(&display.device_key);
                    }
                    let Some(mut vcgt) = self
                        .profile_for(&display.device_key)
                        .map(|info| info.vcgt.clone())
                    else {
                        continue;
                    };
                    if displays::expected_ramp(&vcgt).is_err() {
                        continue;
                    }
                    watched += 1;
                    let key = display.device_key.clone();
                    let gdi = display.gdi_device.clone();
                    let mut curve = displays::expected_ramp(&vcgt)
                        .ok()
                        .map(|ramp| displays::curve_token(&ramp))
                        .unwrap_or(0);
                    let mut kept = self.kept_curve(&key, &gdi, curve);
                    if self.windows_driven(&key)
                        && self.display_by_key(&key).is_some_and(|bound| {
                            displays::ramp_needs_write_kept(&bound.status.ramp, kept)
                        })
                    {
                        self.refresh_one_association(&key);
                        if let Some(info) = self.profile_for(&key) {
                            vcgt = info.vcgt.clone();
                            curve = displays::expected_ramp(&vcgt)
                                .ok()
                                .map(|ramp| displays::curve_token(&ramp))
                                .unwrap_or(0);
                            kept = self.kept_curve(&key, &gdi, curve);
                        } else {
                            continue;
                        }
                    }
                    match displays::apply_ramp_kept(&gdi, &vcgt, kept) {
                        Ok(applied) => {
                            if applied.write == displays::RampWrite::Written {
                                wrote += 1;
                                if self.ramp_alerts.repair_wrote(&key, Instant::now()) {
                                    self.show_ramp_toast(display, RampToast::Fight);
                                }
                            } else {
                                self.ramp_alerts.repair_held(&key, Instant::now());
                            }
                            self.remember_curve(&key, &gdi, &vcgt, &applied.verdict);
                        }
                        Err(message) => {
                            if self.ramp_alerts.repair_failed(&key) {
                                self.show_ramp_toast(display, RampToast::Failed);
                            }
                            errors.push(message);
                        }
                    }
                }
            }
            watch::Order::Linear => {
                for key in self.visual_tests.keys().cloned().collect::<Vec<_>>() {
                    self.visual_restore.insert(key);
                }
                for display in &displays {
                    if self.ignored(&display.device_key) {
                        continue;
                    }
                    if !usable_key(&displays, &display.device_key) {
                        skipped += 1;
                        continue;
                    }
                    if self.auto_blocked(&display.device_key) {
                        continue;
                    }
                    if let Err(message) = self.write_linear(display) {
                        errors.push(message);
                    } else {
                        wrote += 1;
                    }
                }
            }
        }
        if !ramps_read || wrote > 0 || !errors.is_empty() || !matches!(order, watch::Order::Restore)
        {
            self.refresh_ramps_from(displays);
        }
        if self.all_displays_ignored() {
            self.watch = watch::Status {
                text: "All displays are ignored. Huerig is not checking the calibration."
                    .to_string(),
                tone: Tone::Warn,
                mark: watch::Mark::Warn,
            };
            return;
        }
        let status_displays = self.status_displays();
        let error = if errors.is_empty() {
            None
        } else {
            Some(errors.join(" "))
        };
        self.watch = watch::status_line(
            &blocked,
            &status_displays,
            wrote,
            watched,
            skipped,
            error.as_deref(),
            self.display_results(),
        );
    }

    fn show_ramp_toast(&self, display: &displays::ListedDisplay, kind: RampToast) {
        if !self.settings.tray_notifications {
            return;
        }
        let allowed = match kind {
            RampToast::Failed => self.settings.tray_notify_failed,
            RampToast::Fight => self.settings.tray_notify_fight,
        };
        if !allowed {
            return;
        }
        let lang = self.settings.lang();
        let name = self
            .settings
            .names
            .get(&display.device_key)
            .filter(|name| !name.is_empty())
            .cloned()
            .unwrap_or_else(|| display.name.clone());
        let (title, template, tag, notice_kind) = match kind {
            RampToast::Failed => (
                locale::text(lang, "Calibration could not be loaded"),
                locale::text(lang, "Unable to load color calibration for display {}."),
                toast_tag("fail", &display.device_key),
                notify::Kind::Error,
            ),
            RampToast::Fight => (
                locale::text(lang, "Calibration keeps changing"),
                locale::text(
                    lang,
                    "The calibration of {} was restored three times in one minute. Something else is probably repeatedly changing the calibration.",
                ),
                toast_tag("fight", &display.device_key),
                notify::Kind::Warn,
            ),
        };
        notify::show(notify::Notice {
            title: title.to_string(),
            body: template.replacen("{}", &name, 1),
            tag: Some(tag),
            kind: notice_kind,
        });
    }

    fn show_sample_toast(&self) {
        let lang = self.settings.lang();
        notify::show(notify::Notice {
            title: "Huerig".to_string(),
            body: locale::text(lang, "This is a sample tray notification.").to_string(),
            tag: Some("sample".to_string()),
            kind: notify::Kind::Info,
        });
    }

    fn push_phonebox(&mut self) {
        let payload = {
            let Some(Ok(displays)) = self.displays.as_ref() else {
                return;
            };
            phonebox::displays_payload(
                displays,
                &self.settings.ignored,
                &self.settings.names,
                &self.visual_tests,
                self.settings.lang(),
                phonebox::VerboseStatus {
                    green: self.settings.phonebox_verbose_green,
                    yellow: self.settings.phonebox_verbose_yellow,
                    red: self.settings.phonebox_verbose_red,
                },
            )
        };
        self.phonebox.offer(
            self.settings.phonebox_push,
            &self.settings.phonebox_url(),
            &payload,
        );
    }

    fn all_displays_ignored(&self) -> bool {
        match self.displays.as_ref() {
            Some(Ok(displays)) if !displays.is_empty() => displays
                .iter()
                .all(|display| self.ignored(&display.status.listed.device_key)),
            _ => false,
        }
    }

    fn topology_changed(&self, listed: &[displays::ListedDisplay]) -> bool {
        let Some(Ok(displays)) = self.displays.as_ref() else {
            return true;
        };
        if displays.len() != listed.len() {
            return true;
        }
        listed.iter().any(|item| {
            !displays.iter().any(|display| {
                display.status.listed.device_key == item.device_key
                    && display.status.listed.gdi_device == item.gdi_device
            })
        })
    }

    fn windows_driven(&self, device_key: &str) -> bool {
        let Some(display) = self.display_by_key(device_key) else {
            return true;
        };
        !(self.settings.profiles.contains_key(device_key)
            && display
                .working_path
                .as_ref()
                .is_some_and(|path| choice::saved_file_exists(path)))
    }

    fn windows_source_stale(&self, device_key: &str) -> bool {
        let Some(display) = self.display_by_key(device_key) else {
            return true;
        };
        stamp_changed(display.working_path.as_deref(), &self.profile_stamps)
    }

    fn write_linear(&mut self, display: &displays::ListedDisplay) -> Result<(), String> {
        let key = display.device_key.clone();
        let gdi = display.gdi_device.clone();
        let usable_vcgt = self
            .profile_for(&key)
            .is_some_and(|info| displays::expected_ramp(&info.vcgt).is_ok());
        if !self.linear_applied.contains(&key) {
            if !usable_vcgt && !self.linear_backup.contains_key(&key) {
                let ramp = displays::current_ramp(&gdi)
                    .map_err(|_| format!("{gdi}: cannot read the ramp, reset skipped"))?;
                self.linear_backup.insert(key.clone(), ramp);
            } else if !usable_vcgt && displays::current_ramp(&gdi).is_err() {
                return Err(format!("{gdi}: cannot read the ramp, reset skipped"));
            }
            self.linear_applied.insert(key.clone());
        }
        let curve = displays::curve_token(&displays::linear_ramp());
        let kept = self.kept_curve(&key, &gdi, curve);
        let applied = displays::apply_linear_kept(&gdi, kept)?;
        self.remember_token(&key, &gdi, curve, &applied.verdict);
        Ok(())
    }

    fn restore_after_linear(
        &mut self,
        displays: &[displays::ListedDisplay],
        order: watch::Order,
        errors: &mut Vec<String>,
        wrote: &mut usize,
    ) {
        let keys: Vec<String> = self.linear_applied.iter().cloned().collect();
        for key in keys {
            if self.ignored(&key) {
                continue;
            }
            let Some(display) = displays.iter().find(|display| display.device_key == key) else {
                continue;
            };
            if self.auto_blocked(&key) {
                continue;
            }
            if let Some(vcgt) = self
                .profile_for(&key)
                .filter(|info| displays::expected_ramp(&info.vcgt).is_ok())
                .map(|info| info.vcgt.clone())
            {
                match displays::apply_ramp_kept(&display.gdi_device, &vcgt, false) {
                    Ok(applied) => {
                        if applied.write == displays::RampWrite::Written {
                            *wrote += 1;
                        }
                        self.remember_curve(&key, &display.gdi_device, &vcgt, &applied.verdict);
                        self.linear_backup.remove(&key);
                        self.linear_applied.remove(&key);
                        self.ramp_alerts.repair_held(&key, Instant::now());
                    }
                    Err(error) => {
                        if self.ramp_alerts.repair_failed(&key) {
                            self.show_ramp_toast(display, RampToast::Failed);
                        }
                        errors.push(error);
                    }
                }
            } else if let Some(ramp) = self.linear_backup.get(&key).copied() {
                match displays::apply_saved_ramp(&display.gdi_device, &ramp) {
                    Ok(write) => {
                        if write == displays::RampWrite::Written {
                            *wrote += 1;
                        }
                        self.linear_backup.remove(&key);
                        self.linear_applied.remove(&key);
                        self.ramp_alerts.repair_held(&key, Instant::now());
                    }
                    Err(error) => errors.push(error),
                }
            } else {
                self.linear_applied.remove(&key);
            }
        }
        let restore_keys: Vec<String> = self.visual_restore.iter().cloned().collect();
        if order == watch::Order::Restore {
            for key in restore_keys {
                if self.ignored(&key) {
                    continue;
                }
                if self.visual_tests.contains_key(&key) || self.visual_restore.contains(&key) {
                    match self.restore_one_visual(&key) {
                        Ok(true) => *wrote += 1,
                        Ok(false) => {}
                        Err(error) => errors.push(error),
                    }
                }
            }
        }
    }

    fn display_results(&self) -> Vec<watch::DisplayResult> {
        let Some(Ok(displays)) = self.displays.as_ref() else {
            return Vec::new();
        };
        displays
            .iter()
            .filter(|display| !self.ignored(&display.status.listed.device_key))
            .map(|display| {
                let system = matches!(display.status.advanced_color, AdvancedColor::On(_));
                watch::DisplayResult {
                    ramp_ok: !system
                        && matches!(
                            display.status.ramp,
                            RampVerdict::Match | RampVerdict::MatchQuantized { .. }
                        ),
                    skipped: system
                        || matches!(
                            display.status.ramp,
                            RampVerdict::Skipped(_) | RampVerdict::Unreadable(_)
                        ),
                }
            })
            .collect()
    }

    fn status_displays(&self) -> Vec<watch::StatusDisplay> {
        let Some(Ok(displays)) = self.displays.as_ref() else {
            return Vec::new();
        };
        displays
            .iter()
            .filter(|display| !self.ignored(&display.status.listed.device_key))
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
        let ignored = self.settings.ignored.clone();
        let previous = match &self.displays {
            Some(Ok(displays)) => displays.clone(),
            _ => Vec::new(),
        };
        let mut bound = Vec::new();
        for listed in listed {
            let old = previous
                .iter()
                .find(|display| display.status.listed.device_key == listed.device_key);
            let skip_wcs = ignored.get(&listed.device_key).copied().unwrap_or(false);
            bound.push(bind_display(
                listed,
                &choices,
                old,
                follow_windows && !skip_wcs,
                skip_wcs,
            ));
        }
        let listed: Vec<displays::ListedDisplay> = bound
            .iter()
            .map(|display| display.status.listed.clone())
            .collect();
        self.displays = Some(Ok(bound));
        self.remember_stamps();
        self.refresh_ramps_from(listed);
    }

    fn remember_stamps(&mut self) {
        let Some(Ok(displays)) = self.displays.as_ref() else {
            return;
        };
        for display in displays {
            if let Some(path) = display.working_path.as_deref()
                && let Some(stamp) = file_stamp(path)
            {
                self.profile_stamps.insert(path.to_string(), stamp);
            }
        }
    }

    fn refresh_ramps(&mut self) {
        let Some(Ok(displays)) = self.displays.as_ref() else {
            return;
        };
        let listed = displays
            .iter()
            .map(|display| display.status.listed.clone())
            .collect();
        self.refresh_ramps_from(listed);
    }

    fn refresh_ramps_from(&mut self, listed: Vec<displays::ListedDisplay>) {
        let Some(Ok(displays)) = self.displays.as_ref() else {
            return;
        };
        let ignored = self.settings.ignored.clone();
        let watched: Vec<displays::ListedDisplay> = listed
            .iter()
            .filter(|display| !ignored.get(&display.device_key).copied().unwrap_or(false))
            .cloned()
            .collect();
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
        match displays::inspect_listed(watched, |key| curves.get(key).cloned().unwrap_or(Ok(None)))
        {
            Ok(status) => {
                if let Some(Ok(displays)) = self.displays.as_mut() {
                    for display in displays {
                        if ignored
                            .get(&display.status.listed.device_key)
                            .copied()
                            .unwrap_or(false)
                        {
                            if let Some(fresh) = listed.iter().find(|item| {
                                item.device_key == display.status.listed.device_key
                                    && item.gdi_device == display.status.listed.gdi_device
                            }) {
                                display.status.listed = fresh.clone();
                            }
                            continue;
                        }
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
        let ignored = self.settings.ignored.clone();
        let stamps = self.profile_stamps.clone();
        for display in displays.iter_mut() {
            let key = display.status.listed.device_key.clone();
            if ignored.get(&key).copied().unwrap_or(false) {
                continue;
            }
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
            let path_changed = resolved.path != display.working_path;
            let content_changed = stamp_changed(resolved.path.as_deref(), &stamps);
            if path_changed
                || content_changed
                || (resolved.chosen
                    && display
                        .profile
                        .as_ref()
                        .is_some_and(|profile| profile.is_err()))
            {
                let listed = display.status.listed.clone();
                let rebound = bind_display(listed, &choices, None, true, false);
                if content_changed
                    && rebound
                        .profile
                        .as_ref()
                        .is_some_and(|profile| profile.is_err())
                {
                    display.profile = rebound.profile;
                    display.choice_note =
                        Some("the profile changed and cannot be read".to_string());
                    display.working_path = resolved.path;
                    continue;
                }
                *display = rebound;
                continue;
            }
            display.choice_note = resolved.note;
            display.association = Some(association_for(
                &key,
                display.working_path.as_deref(),
                windows,
            ));
        }
        self.remember_stamps();
        self.refresh_ramps();
    }

    fn refresh_one_association(&mut self, device_key: &str) {
        if self.ignored(device_key) {
            return;
        }
        let Some(Ok(displays)) = self.displays.as_mut() else {
            return;
        };
        let choices = self.settings.profiles.clone();
        let stamps = self.profile_stamps.clone();
        {
            let Some(display) = displays
                .iter_mut()
                .find(|display| display.status.listed.device_key == device_key)
            else {
                return;
            };
            let key = display.status.listed.device_key.clone();
            let windows = match windows_path(&key) {
                Ok(path) => path,
                Err(error) => {
                    display.association = Some(Association::Failed(error));
                    return;
                }
            };
            let saved = choices.get(&key).map(String::as_str);
            let saved_exists = saved.is_some_and(choice::saved_file_exists);
            let resolved = choice::resolve(saved, windows.as_deref(), saved_exists);
            let path_changed = resolved.path != display.working_path;
            let content_changed = stamp_changed(resolved.path.as_deref(), &stamps);
            if path_changed
                || content_changed
                || (resolved.chosen
                    && display
                        .profile
                        .as_ref()
                        .is_some_and(|profile| profile.is_err()))
            {
                let listed = display.status.listed.clone();
                let rebound = bind_display(listed, &choices, None, true, false);
                if content_changed
                    && rebound
                        .profile
                        .as_ref()
                        .is_some_and(|profile| profile.is_err())
                {
                    display.profile = rebound.profile;
                    display.choice_note =
                        Some("the profile changed and cannot be read".to_string());
                    display.working_path = resolved.path;
                } else {
                    *display = rebound;
                }
            } else {
                display.choice_note = resolved.note;
                display.association = Some(association_for(
                    &key,
                    display.working_path.as_deref(),
                    windows,
                ));
            }
        }
        self.remember_stamps();
        self.refresh_ramps();
    }

    fn fill_settings_drafts(&mut self) {
        self.lang_draft = self.settings.lang();
        self.exceptions_draft = locale::exceptions_text(&self.settings.exceptions);
        self.run_at_startup_draft = self.settings.run_at_startup;
        self.tray_mode_draft = self.settings.tray_mode;
        self.tray_icons_draft = self.settings.tray_icons.clone();
        self.watch_seconds_draft = self.settings.watch_seconds().to_string();
        self.phonebox_push_draft = self.settings.phonebox_push;
        self.phonebox_url_draft = self.settings.phonebox_url();
        self.phonebox_verbose_green_draft = self.settings.phonebox_verbose_green;
        self.phonebox_verbose_yellow_draft = self.settings.phonebox_verbose_yellow;
        self.phonebox_verbose_red_draft = self.settings.phonebox_verbose_red;
        self.tray_notifications_draft = self.settings.tray_notifications;
        self.tray_notify_failed_draft = self.settings.tray_notify_failed;
        self.tray_notify_fight_draft = self.settings.tray_notify_fight;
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
        let mut next = self.settings.clone();
        next.set_lang(self.lang_draft);
        next.exceptions = locale::exceptions_from_text(&self.exceptions_draft);
        next.run_at_startup = self.run_at_startup_draft;
        next.tray_mode = self.tray_mode_draft;
        next.tray_icons = self.tray_icons_draft.clone();
        next.watch_seconds = locale::usable_watch_seconds(
            self.watch_seconds_draft.trim().parse::<u64>().unwrap_or(0),
        );
        next.phonebox_push = self.phonebox_push_draft;
        next.phonebox_url = locale::usable_phonebox_url(&self.phonebox_url_draft);
        next.phonebox_verbose_green = self.phonebox_verbose_green_draft;
        next.phonebox_verbose_yellow = self.phonebox_verbose_yellow_draft;
        next.phonebox_verbose_red = self.phonebox_verbose_red_draft;
        next.tray_notifications = self.tray_notifications_draft;
        next.tray_notify_failed = self.tray_notify_failed_draft;
        next.tray_notify_fight = self.tray_notify_fight_draft;
        for (key, draft) in &self.name_drafts {
            let name = draft.trim();
            if name.is_empty() {
                next.names.remove(key);
            } else {
                next.names.insert(key.clone(), name.to_string());
            }
        }
        if let Err(file) = self.persist_settings(next) {
            self.settings_error = Some(file);
            return;
        }
        self.next_ramp = Instant::now() + self.watch_wait();
        match startup::sync_run_at_startup(self.settings.run_at_startup) {
            Ok(()) => {
                self.settings_error = None;
                self.settings_open = false;
                self.tray_rebuild_failed = None;
                self.sync_trays();
            }
            Err(startup) => {
                self.settings_error = Some(format!("settings saved, {startup}"));
                self.tray_rebuild_failed = None;
                self.sync_trays();
            }
        }
    }

    fn persist_settings(&mut self, next: locale::Settings) -> Result<(), String> {
        if self.settings_unreadable.is_some() {
            locale::keep_unreadable_settings(&locale::settings_path())?;
        }
        locale::save_settings(&next)?;
        self.settings = next;
        self.settings_unreadable = None;
        Ok(())
    }

    fn save_profile_choice(&mut self, device_key: &str, path: &str) -> Result<(), String> {
        if device_key.is_empty() {
            return Err("missing device key, the choice is not saved".to_string());
        }
        let mut next = self.settings.clone();
        next.profiles
            .insert(device_key.to_string(), path.to_string());
        self.persist_settings(next)
    }

    fn set_ignored(&mut self, device_key: &str, ignored: bool) -> Result<(), String> {
        if ignored
            && (self.visual_tests.contains_key(device_key)
                || self.visual_restore.contains(device_key))
        {
            self.visual_restore.insert(device_key.to_string());
            let _ = self.restore_one_visual(device_key);
            self.visual_tests.remove(device_key);
            self.visual_restore.remove(device_key);
        }
        let mut next = self.settings.clone();
        if ignored {
            next.ignored.insert(device_key.to_string(), true);
        } else {
            next.ignored.remove(device_key);
        }
        self.persist_settings(next)?;
        if !ignored {
            self.reload_displays(true);
        }
        self.tray_rebuild_failed = None;
        self.sync_trays();
        self.run_watch();
        Ok(())
    }

    fn restore_windows_profile(&mut self, device_key: &str) -> Result<(), String> {
        if !self.settings.profiles.contains_key(device_key) {
            return Err("No profile was chosen in Huerig for this display.".to_string());
        }
        let mut next = self.settings.clone();
        next.profiles.remove(device_key);
        self.persist_settings(next)?;
        self.reload_displays(true);
        Ok(())
    }
}

struct WindowApp<'a> {
    runtime: &'a mut Runtime,
}

impl eframe::App for WindowApp<'_> {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.runtime.poll_tray();
        self.runtime.poll_menu(Some(ctx));
        self.runtime.poll_notify(Some(ctx));
        if hover::is_fading() {
            hover::tick_fade();
        }
        if self.runtime.quit {
            self.runtime.shutdown();
        }
        self.runtime.tick_background();
        self.runtime.arm_note_timeout();
        self.runtime.expire_note();
        ctx.request_repaint_after(self.runtime.note_repaint_wait(if hover::is_fading() {
            15
        } else {
            200
        }));
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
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
                settings_error: self.runtime.settings_error.as_deref(),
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
                watch_seconds_draft: &mut self.runtime.watch_seconds_draft,
                phonebox_push_draft: &mut self.runtime.phonebox_push_draft,
                phonebox_url_draft: &mut self.runtime.phonebox_url_draft,
                phonebox_verbose_green_draft: &mut self.runtime.phonebox_verbose_green_draft,
                phonebox_verbose_yellow_draft: &mut self.runtime.phonebox_verbose_yellow_draft,
                phonebox_verbose_red_draft: &mut self.runtime.phonebox_verbose_red_draft,
                tray_notifications_draft: &mut self.runtime.tray_notifications_draft,
                tray_notify_failed_draft: &mut self.runtime.tray_notify_failed_draft,
                tray_notify_fight_draft: &mut self.runtime.tray_notify_fight_draft,
                identify,
                ignored: &self.runtime.settings.ignored,
                profiles: &self.runtime.settings.profiles,
                settings_unreadable: self.runtime.settings_unreadable.as_deref(),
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
            Some(crate::ui::WindowAction::RestoreWindows { gdi, device_key }) => {
                let restored = match self.runtime.restore_windows_profile(&device_key) {
                    Ok(()) => note(&gdi, "", false),
                    Err(error) => note(&gdi, &error, true),
                };
                self.runtime.remember_note(restored);
                ui.ctx().request_repaint();
            }
            Some(crate::ui::WindowAction::Ignore {
                device_key,
                ignored,
            }) => {
                if let Err(error) = self.runtime.set_ignored(&device_key, ignored) {
                    self.runtime.settings_error = Some(error);
                }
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
            Some(crate::ui::WindowAction::SampleNotification) => {
                self.runtime.show_sample_toast();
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

struct SettingsApp<'a> {
    runtime: &'a mut Runtime,
}

impl eframe::App for SettingsApp<'_> {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.runtime.poll_tray();
        self.runtime.poll_menu(Some(ctx));
        self.runtime.poll_notify(Some(ctx));
        if hover::is_fading() {
            hover::tick_fade();
        }
        if self.runtime.quit {
            self.runtime.shutdown();
        }
        if self.runtime.open_window || !self.runtime.settings_open {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.runtime.tick_background();
        ctx.request_repaint_after(Duration::from_millis(if hover::is_fading() {
            15
        } else {
            200
        }));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let action = paint_settings(
            ui,
            &mut crate::ui::WindowView {
                tray_error: self.runtime.tray_error.as_deref(),
                settings_error: self.runtime.settings_error.as_deref(),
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
                watch_seconds_draft: &mut self.runtime.watch_seconds_draft,
                phonebox_push_draft: &mut self.runtime.phonebox_push_draft,
                phonebox_url_draft: &mut self.runtime.phonebox_url_draft,
                phonebox_verbose_green_draft: &mut self.runtime.phonebox_verbose_green_draft,
                phonebox_verbose_yellow_draft: &mut self.runtime.phonebox_verbose_yellow_draft,
                phonebox_verbose_red_draft: &mut self.runtime.phonebox_verbose_red_draft,
                tray_notifications_draft: &mut self.runtime.tray_notifications_draft,
                tray_notify_failed_draft: &mut self.runtime.tray_notify_failed_draft,
                tray_notify_fight_draft: &mut self.runtime.tray_notify_fight_draft,
                identify: self
                    .runtime
                    .identify_until
                    .is_some_and(|until| until > Instant::now()),
                ignored: &self.runtime.settings.ignored,
                profiles: &self.runtime.settings.profiles,
                settings_unreadable: self.runtime.settings_unreadable.as_deref(),
            },
        );
        match action {
            Some(crate::ui::WindowAction::SaveSettings) => {
                self.runtime.commit_settings_drafts();
                if self.runtime.settings_error.is_none() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            Some(crate::ui::WindowAction::CancelSettings) => {
                self.runtime.settings_open = false;
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(crate::ui::WindowAction::AddDefaultProcesses) => {
                let lines = locale::exceptions_from_text(&self.runtime.exceptions_draft);
                self.runtime.exceptions_draft =
                    locale::exceptions_text(&watch::add_missing_defaults(&lines));
                ui.ctx().request_repaint();
            }
            Some(crate::ui::WindowAction::SampleNotification) => {
                self.runtime.show_sample_toast();
            }
            Some(crate::ui::WindowAction::DismissIdentify) => {
                self.runtime.identify_until = None;
                ui.ctx().request_repaint();
            }
            _ => {}
        }
        if self
            .runtime
            .identify_until
            .is_some_and(|until| until > Instant::now())
            && let Some(Ok(displays)) = self.runtime.displays.as_ref()
            && crate::ui::draw_identify(
                ui.ctx(),
                self.runtime.settings.lang(),
                displays,
                &self.runtime.settings.names,
            )
        {
            self.runtime.identify_until = None;
            ui.ctx().request_repaint();
        }
    }
}

fn run_settings(runtime: &mut Runtime) -> eframe::Result {
    runtime.settings_only = true;
    runtime.settings_open = true;
    runtime.fill_settings_drafts();
    runtime.refresh_displays = true;
    let scale = displays::system_scale().max(0.1);
    let (_, work_h) = displays::primary_work_area().unwrap_or((1920, 1080));
    let height = 960.0_f32.min((work_h as f32 / scale - 48.0).max(420.0));
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(locale::text(runtime.settings.lang(), "Settings"))
        .with_inner_size([560.0, height])
        .with_min_inner_size([420.0, 420.0]);
    if let Ok((icon_w, icon_h, rgba)) = icons::window_rgba() {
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
        "Huerig Settings",
        options,
        Box::new(move |cc| {
            let mut fonts = egui::FontDefinitions::default();
            egui_phosphor_icons::add_fonts(&mut fonts);
            cc.egui_ctx.set_fonts(fonts);
            ui::apply_theme(&cc.egui_ctx);
            Ok(Box::new(SettingsApp { runtime }))
        }),
    )
}

impl Drop for SettingsApp<'_> {
    fn drop(&mut self) {
        self.runtime.settings_only = false;
        self.runtime.settings_open = false;
    }
}

struct IdentifyApp<'a> {
    runtime: &'a mut Runtime,
}

impl eframe::App for IdentifyApp<'_> {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.runtime.poll_tray();
        self.runtime.poll_menu(Some(ctx));
        self.runtime.poll_notify(Some(ctx));
        if hover::is_fading() {
            hover::tick_fade();
        }
        if self.runtime.quit {
            self.runtime.shutdown();
        }
        if self.runtime.open_window
            || self.runtime.open_settings
            || self
                .runtime
                .identify_until
                .is_none_or(|until| until <= Instant::now())
        {
            self.runtime.identify_until = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        self.runtime.tick_background();
        ctx.request_repaint_after(Duration::from_millis(if hover::is_fading() {
            15
        } else {
            200
        }));
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let Some(Ok(displays)) = self.runtime.displays.as_ref() else {
            self.runtime.identify_until = None;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        let Some((first, rest)) = displays.split_first() else {
            self.runtime.identify_until = None;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        };
        let lang = self.runtime.settings.lang();
        let names = &self.runtime.settings.names;
        let mut dismiss = crate::ui::paint_identify_overlay(ui, lang, first, names);
        if crate::ui::draw_identify(ui.ctx(), lang, rest, names) {
            dismiss = true;
        }
        if dismiss {
            self.runtime.identify_until = None;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}

fn run_identify(runtime: &mut Runtime) -> eframe::Result {
    runtime.refresh_displays = true;
    runtime.tick_background();
    let Some(Ok(displays)) = runtime.displays.as_ref() else {
        runtime.identify_until = None;
        return Ok(());
    };
    let Some(first) = displays.first() else {
        runtime.identify_until = None;
        return Ok(());
    };
    let viewport = crate::ui::identify_viewport(first);
    let options = eframe::NativeOptions {
        viewport,
        run_and_return: true,
        ..Default::default()
    };
    eframe::run_native(
        "Huerig Identify",
        options,
        Box::new(move |cc| {
            let mut fonts = egui::FontDefinitions::default();
            egui_phosphor_icons::add_fonts(&mut fonts);
            cc.egui_ctx.set_fonts(fonts);
            ui::apply_theme(&cc.egui_ctx);
            Ok(Box::new(IdentifyApp { runtime }))
        }),
    )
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
    if let Ok((icon_w, icon_h, rgba)) = icons::window_rgba() {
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
    skip_wcs: bool,
) -> BoundDisplay {
    let key = listed.device_key.clone();
    let saved = choices.get(&key).map(String::as_str);
    let saved_exists = saved.is_some_and(choice::saved_file_exists);
    let windows = if skip_wcs {
        Ok(previous.and_then(|display| match &display.association {
            Some(Association::Same { path } | Association::Other { path }) => Some(path.clone()),
            _ => None,
        }))
    } else if follow_windows || previous.is_none() || saved.is_none() {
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
    _device_key: &str,
    working: Option<&str>,
    windows: Option<String>,
) -> Association {
    match (working, windows) {
        (Some(path), Some(windows_path)) => {
            match wcs::profiles_match(Path::new(path), Path::new(&windows_path)) {
                Ok(true) => Association::Same { path: windows_path },
                Ok(false) => Association::Other { path: windows_path },
                Err(error) => Association::Failed(error),
            }
        }
        (Some(_), None) => Association::None,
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

fn combined_shared_load(notes: &[Note]) -> Option<Note> {
    if notes.is_empty() {
        return None;
    }
    let bad: Vec<&str> = notes
        .iter()
        .filter(|note| note.bad)
        .map(|note| note.text.as_str())
        .collect();
    if !bad.is_empty() {
        return Some(note("", &bad.join(" "), true));
    }
    let written = notes
        .iter()
        .any(|note| note.text == displays::RampWrite::Written.label());
    let text = if written {
        displays::RampWrite::Written.label()
    } else {
        displays::RampWrite::Already.label()
    };
    Some(note("", text, false))
}

fn wcs_child(args: &[String]) -> Result<wcs::Report, String> {
    let exe =
        std::env::current_exe().map_err(|error| format!("cannot find huerig.exe: {error}"))?;
    let mut child = std::process::Command::new(exe)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("the short process could not start: {error}"))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > Duration::from_secs(8) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the short process timed out".to_string());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => {
                let _ = child.kill();
                return Err(format!("the short process could not start: {error}"));
            }
        }
    }
    let output = child
        .wait_with_output()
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

enum PickResult {
    Path(PathBuf),
    Cancelled,
    Failed(String),
}

fn pick_profile_file(lang: locale::Lang) -> PickResult {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY,
        OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    let mut file = vec![0u16; 32768];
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
        let code = unsafe { CommDlgExtendedError() };
        return if code == 0 {
            PickResult::Cancelled
        } else {
            PickResult::Failed(format!("profile dialog failed ({code})"))
        };
    }
    let Some(end) = file.iter().position(|unit| *unit == 0) else {
        return PickResult::Failed("profile path is too long".to_string());
    };
    let path = String::from_utf16_lossy(&file[..end]);
    if path.is_empty() {
        PickResult::Cancelled
    } else {
        PickResult::Path(PathBuf::from(path))
    }
}

fn load_key_of(id: &MenuId) -> Option<String> {
    id.0.strip_prefix("load:").map(str::to_string)
}

fn displays_need_reload(displays: &Option<Result<Vec<BoundDisplay>, String>>) -> bool {
    displays.is_none() || matches!(displays, Some(Err(_)))
}

fn usable_key(listed: &[displays::ListedDisplay], key: &str) -> bool {
    !key.is_empty()
        && listed
            .iter()
            .filter(|display| display.device_key == key)
            .count()
            == 1
}

fn file_stamp(path: &str) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(FileStamp {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

fn stamp_changed(path: Option<&str>, stamps: &HashMap<String, FileStamp>) -> bool {
    let Some(path) = path else {
        return false;
    };
    match (stamps.get(path), file_stamp(path)) {
        (Some(old), Some(now)) => old != &now,
        (None, Some(_)) => true,
        (Some(_), None) => true,
        (None, None) => false,
    }
}

fn append_info(menu: &Menu, id: String, text: &str) -> Result<(), String> {
    menu.append(&MenuItem::with_id(MenuId::new(id), text, false, None))
        .map_err(|error| error.to_string())
}

fn open_windows_display_settings() {
    let operation: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = "ms-settings:display\0".encode_utf16().collect();
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn enable_dpi_awareness() {
    unsafe {
        windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
}

fn tray_place(rect: Rect) -> (i32, i32, i32, i32) {
    (
        rect.position.x.round() as i32,
        rect.position.y.round() as i32,
        rect.size.width as i32,
        rect.size.height as i32,
    )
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

fn claim_single_instance() -> bool {
    static HELD: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let name: Vec<u16> = "Local\\HuerigInstance"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe { SetLastError(0) };
    let handle = unsafe { CreateMutexW(ptr::null(), 1, name.as_ptr()) };
    if handle.is_null() {
        return true;
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(handle);
        }
        return false;
    }
    let _ = HELD.set(handle as usize);
    true
}

fn pump_messages() -> bool {
    unsafe {
        let mut quit = false;
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            hover::hide_if_clicked();
            if msg.message == WM_QUIT {
                quit = true;
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        quit
    }
}

fn toast_tag(prefix: &str, key: &str) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in key.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{prefix}-{hash:016x}")
}

fn wait_for_messages(timeout_ms: u32) {
    unsafe {
        MsgWaitForMultipleObjectsEx(0, ptr::null(), timeout_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(key: &str, gdi: &str) -> displays::ListedDisplay {
        displays::ListedDisplay {
            name: "panel".to_string(),
            gdi_device: gdi.to_string(),
            device_key: key.to_string(),
            primary: true,
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
            work_left: 0,
            work_top: 0,
            work_width: 1920,
            work_height: 1040,
            mode_width: 1920,
            mode_height: 1080,
            bits_per_channel: 8,
            refresh_hz: 60,
        }
    }

    #[test]
    fn enumeration_error_is_retried_on_the_next_watch() {
        let failed: Option<Result<Vec<BoundDisplay>, String>> =
            Some(Err("cannot list displays".to_string()));
        assert!(displays_need_reload(&None));
        assert!(displays_need_reload(&failed));
        assert!(!displays_need_reload(&Some(Ok(Vec::new()))));
    }

    #[test]
    fn empty_or_duplicate_keys_are_not_writable() {
        let one = vec![listed("DISPLAY\\GSM\\1", r"\\.\DISPLAY1")];
        assert!(usable_key(&one, "DISPLAY\\GSM\\1"));
        assert!(!usable_key(&one, ""));
        let dup = vec![
            listed("DISPLAY\\GSM\\1", r"\\.\DISPLAY1"),
            listed("DISPLAY\\GSM\\1", r"\\.\DISPLAY2"),
        ];
        assert!(!usable_key(&dup, "DISPLAY\\GSM\\1"));
    }

    #[test]
    fn toast_tags_stay_short_and_differ_for_long_keys() {
        let first = toast_tag(
            "fail",
            r"\Registry\Machine\System\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0001",
        );
        let second = toast_tag(
            "fail",
            r"\Registry\Machine\System\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0002",
        );
        assert_ne!(first, second);
        assert!(first.len() <= 64);
        assert!(second.len() <= 64);
        assert_eq!(
            toast_tag("fight", "DISPLAY\\GSM\\1"),
            toast_tag("fight", "DISPLAY\\GSM\\1")
        );
    }

    #[test]
    fn profile_stamp_changes_when_the_file_content_changes() {
        let dir = std::env::temp_dir().join(format!("huerig-stamp-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("profile.icc");
        std::fs::write(&path, b"one").expect("write");
        let path_text = path.display().to_string();
        let mut stamps = HashMap::new();
        stamps.insert(path_text.clone(), file_stamp(&path_text).expect("stamp"));
        assert!(!stamp_changed(Some(&path_text), &stamps));
        std::fs::write(&path, b"two-bytes").expect("rewrite");
        assert!(stamp_changed(Some(&path_text), &stamps));
        let other = dir.join("other.icc");
        std::fs::write(&other, b"one").expect("other");
        assert!(stamp_changed(Some(&other.display().to_string()), &stamps));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&other);
        let _ = std::fs::remove_dir(&dir);
    }
}
