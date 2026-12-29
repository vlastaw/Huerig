//! Window drawing for the tray app and for the picture tests.
//!
//! The app still talks to Windows. This module only paints a prepared view.

use std::collections::HashMap;
use std::path::Path;

use eframe::egui::{self, Color32};
use egui_phosphor_icons::icons;

use crate::displays::{self, AdvancedColor, RampVerdict};
use crate::icc::{self, ProfileInfo};
use crate::locale::{self, Lang};
use crate::watch::{Mark, Status as WatchStatus};
use crate::wcs::Association;

const PANEL: Color32 = Color32::from_rgb(0x32, 0x32, 0x32);
const ACCENT: Color32 = Color32::from_rgb(0x37, 0x8e, 0xf0);
const GOOD: Color32 = Color32::from_rgb(80, 170, 110);
const WARN: Color32 = Color32::from_rgb(220, 170, 70);
const BAD: Color32 = Color32::from_rgb(220, 80, 70);
const MUTED: Color32 = Color32::from_rgb(160, 160, 160);
const GOOD_FILL: Color32 = Color32::from_rgb(36, 64, 46);
const WARN_FILL: Color32 = Color32::from_rgb(72, 58, 28);
const BAD_FILL: Color32 = Color32::from_rgb(72, 36, 34);

/// One display and the profile the window is working with.
#[derive(Clone)]
pub struct BoundDisplay {
    pub status: displays::DisplayStatus,
    pub profile: Option<Result<ProfileInfo, String>>,
    pub working_path: Option<String>,
    pub choice_note: Option<String>,
    pub association: Option<Association>,
}

/// Result of the last button press, shown on the display that caused it.
#[derive(Clone)]
pub struct Note {
    pub gdi: String,
    pub text: String,
    pub bad: bool,
}

/// Everything the window needs in order to paint one frame.
pub struct WindowView<'a> {
    pub tray_error: Option<&'a str>,
    pub watch: &'a WatchStatus,
    pub displays: Option<&'a Result<Vec<BoundDisplay>, String>>,
    pub note: Option<&'a Note>,
    pub visual_tests: &'a HashMap<String, displays::VisualTest>,
    pub watch_block: Option<&'a str>,
    pub lang: Lang,
    pub names: &'a HashMap<String, String>,
    pub settings_open: &'a mut bool,
    pub name_drafts: &'a mut HashMap<String, String>,
    pub lang_draft: &'a mut Lang,
    pub exceptions_draft: &'a mut String,
    pub run_at_startup_draft: &'a mut bool,
    pub tray_mode_draft: &'a mut locale::TrayMode,
    pub tray_icons_draft: &'a mut HashMap<String, bool>,
    pub watch_seconds_draft: &'a mut String,
    pub identify: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusTone {
    Good,
    Warn,
    Bad,
}

impl StatusTone {
    pub fn text_rgb(self) -> [u8; 3] {
        match self {
            Self::Good => [80, 170, 110],
            Self::Warn => [220, 170, 70],
            Self::Bad => [220, 80, 70],
        }
    }

    pub fn fill_rgb(self) -> [u8; 3] {
        match self {
            Self::Good => [36, 64, 46],
            Self::Warn => [72, 58, 28],
            Self::Bad => [72, 36, 34],
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TrayFact {
    pub name: String,
    pub mode: String,
    pub status: String,
    pub tone: StatusTone,
}

/// What the user asked for. The app turns this into a real job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowAction {
    Refresh,
    Pick {
        gdi: String,
        device_key: String,
    },
    Ramp {
        gdi: String,
        device_key: String,
    },
    Assign {
        gdi: String,
        device_key: String,
    },
    Visual {
        gdi: String,
        device_key: String,
        test: displays::VisualTest,
    },
    OpenSettings,
    SaveSettings,
    CancelSettings,
    AddDefaultProcesses,
    Identify,
    DismissIdentify,
}

/// Dark theme, set once. Later widgets inherit it.
pub fn apply_theme(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.global_style_mut(|style| {
        style.visuals.panel_fill = PANEL;
        style.visuals.window_fill = PANEL;
        style.visuals.selection.bg_fill = ACCENT;
        style.visuals.hyperlink_color = ACCENT;
        style.spacing.item_spacing = egui::vec2(8.0, 4.0);
        style.spacing.window_margin = egui::Margin::same(8);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
        style.spacing.interact_size.y = 24.0;
        style.spacing.scroll.kinetic.rubber_band = false;
        style.interaction.selectable_labels = false;
    });
}

/// Paint the top bar and the display cards.
/// Returns at most one action and the height needed to show collapsed cards.
pub fn draw_window_fitted(
    ui: &mut egui::Ui,
    view: &mut WindowView<'_>,
) -> (Option<WindowAction>, f32) {
    let lang = view.lang;
    let mut action = None;
    let mut fitted_height = 0.0;
    let top = egui::Panel::top("watch").show(ui, |ui| {
        egui::containers::Sides::new().height(24.0).show(
            ui,
            |ui| {
                ui.label(icons::MONITOR.regular());
                ui.heading("Huerig");
            },
            |ui| {
                if ui
                    .button((icons::GEAR.regular(), locale::text(lang, "Settings")))
                    .clicked()
                {
                    action = Some(WindowAction::OpenSettings);
                }
                if ui
                    .button((
                        icons::ARROW_CLOCKWISE.regular(),
                        locale::text(lang, "Refresh"),
                    ))
                    .clicked()
                {
                    action = Some(WindowAction::Refresh);
                }
            },
        );
        ui.add_space(6.0);
        draw_overall_status(ui, view.watch, lang);
    });
    fitted_height += top.response.rect.height();

    let central = egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(error) = view.tray_error {
                    ui.colored_label(
                        BAD,
                        format!(
                            "{} {error}",
                            locale::text(lang, "The tray icon could not be created:")
                        ),
                    );
                    ui.add_space(8.0);
                }
                match view.displays {
                    None => {
                        ui.label(locale::text(lang, "Displays load with the window."));
                    }
                    Some(Err(error)) => {
                        ui.colored_label(BAD, error);
                    }
                    Some(Ok(displays)) if displays.is_empty() => {
                        ui.label(locale::text(lang, "No attached display."));
                    }
                    Some(Ok(displays)) => {
                        for display in displays {
                            if let Some(click) = show_display(
                                ui,
                                display,
                                view.note,
                                view.visual_tests
                                    .get(&display.status.listed.device_key)
                                    .copied(),
                                view.watch_block,
                                lang,
                                view.names,
                            ) {
                                action = Some(click);
                            }
                        }
                    }
                }
            })
    });
    let margin = central.response.rect.height() - central.inner.inner_rect.height();
    fitted_height += central.inner.content_size.y + margin.max(0.0);
    if *view.settings_open
        && let Some(settings_action) = draw_settings(ui.ctx(), view)
    {
        action = Some(settings_action);
    }
    if view.identify
        && let Some(Ok(displays)) = view.displays
        && draw_identify(ui.ctx(), view.lang, displays, view.names)
    {
        action = Some(WindowAction::DismissIdentify);
    }
    (action, fitted_height)
}

fn draw_overall_status(ui: &mut egui::Ui, watch: &WatchStatus, lang: Lang) {
    let (icon, color, fill) = status_look(watch.mark);
    let text = locale::say(lang, &watch.text);
    egui::Frame::new()
        .fill(fill)
        .inner_margin(8)
        .corner_radius(4)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(icon.fill().color(color));
                ui.add(egui::Label::new(egui::RichText::new(text).size(16.0).color(color)).wrap());
            });
        });
}

fn status_look(mark: Mark) -> (egui_phosphor_icons::Icon, Color32, Color32) {
    match mark {
        Mark::Unchecked => (icons::CIRCLE_DASHED, BAD, BAD_FILL),
        Mark::Error => (icons::WARNING, BAD, BAD_FILL),
        Mark::Applied => (icons::CHECK_CIRCLE, GOOD, GOOD_FILL),
        Mark::Restored => (icons::ARROW_COUNTER_CLOCKWISE, GOOD, GOOD_FILL),
        Mark::Warn => (icons::WARNING, WARN, WARN_FILL),
        Mark::Process => (icons::PROHIBIT, WARN, WARN_FILL),
        Mark::Exception => (icons::EYE_SLASH, WARN, WARN_FILL),
    }
}

fn show_display(
    ui: &mut egui::Ui,
    display: &BoundDisplay,
    note: Option<&Note>,
    active_test: Option<displays::VisualTest>,
    watch_block: Option<&str>,
    lang: Lang,
    names: &HashMap<String, String>,
) -> Option<WindowAction> {
    let listed = &display.status.listed;
    let mut action = None;
    ui.push_id(&listed.device_key, |ui| {
        egui::Frame::group(ui.style())
            .inner_margin(8)
            .show(ui, |ui| {
                ui.allocate_space(egui::vec2(ui.available_width(), 0.0));
                ui.horizontal_wrapped(|ui| {
                    let custom = names
                        .get(&listed.device_key)
                        .map(String::as_str)
                        .filter(|name| !name.is_empty());
                    ui.heading(custom.unwrap_or(&listed.name));
                    let mut marks = String::new();
                    if custom.is_some() {
                        marks.push_str(&format!("[{}]", listed.name));
                    }
                    if listed.primary {
                        marks.push_str(&format!("[{}]", locale::text(lang, "primary")));
                    }
                    if !marks.is_empty() {
                        ui.weak(marks);
                    }
                    if ui
                        .button((icons::MONITOR.regular(), locale::text(lang, "Identify")))
                        .clicked()
                    {
                        action = Some(WindowAction::Identify);
                    }
                });
                ui.label(mode_line(
                    listed,
                    display.status.advanced_color,
                    lang,
                ));

                let (profile_text, profile_color, profile_icon) = profile_status(display, lang);
                ui.label(locale::text(lang, "Calibration"));
                draw_calibration(ui, display, lang);
                ui.horizontal_wrapped(|ui| {
                    ui.label(locale::text(lang, "Windows profile"));
                    status_value(ui, profile_icon, profile_color, &profile_text);
                });

                match &display.profile {
                    Some(Ok(info)) => {
                        ui.add(
                            egui::Label::new(format!(
                                "{} {}",
                                locale::text(lang, "ICC:"),
                                info.description
                            ))
                            .wrap(),
                        );
                        ui.label(format!(
                            "{} {}",
                            locale::text(lang, "File:"),
                            file_name(&info.path)
                        ));
                    }
                    Some(Err(error)) => {
                        if let Some(path) = &display.working_path {
                            ui.label(format!(
                                "{} {}",
                                locale::text(lang, "File:"),
                                file_name(path)
                            ));
                        }
                        ui.colored_label(BAD, locale::say(lang, error));
                    }
                    None => {
                        ui.label(locale::text(lang, "No profile is selected for this display."));
                    }
                }
                if let Some(note) = &display.choice_note {
                    ui.colored_label(WARN, locale::say(lang, note));
                }

                let profile_ok = matches!(display.profile, Some(Ok(_)));
                let test_ready = display
                    .profile
                    .as_ref()
                    .and_then(|profile| profile.as_ref().ok())
                    .is_some_and(|info| displays::expected_ramp(&info.vcgt).is_ok());

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button((
                            icons::FOLDER_OPEN.regular(),
                            locale::text(lang, "Open profile"),
                        ))
                        .on_hover_text(locale::text(
                            lang,
                            "Opens an ICC file and loads it in Huerig. Windows assignment does not change.",
                        ))
                        .clicked()
                    {
                        action = Some(WindowAction::Pick {
                            gdi: listed.gdi_device.clone(),
                            device_key: listed.device_key.clone(),
                        });
                    }
                    if action_button(
                        ui,
                        profile_ok,
                        icons::UPLOAD_SIMPLE.regular(),
                        locale::text(lang, "Load calibration"),
                        locale::text(
                            lang,
                            "Writes this profile's calibration curve to the display once, only if it differs.",
                        ),
                        locale::text(lang, "The profile for this display is not loaded."),
                    ) {
                        action = Some(WindowAction::Ramp {
                            gdi: listed.gdi_device.clone(),
                            device_key: listed.device_key.clone(),
                        });
                    }
                    if action_button(
                        ui,
                        profile_ok,
                        icons::LINK.regular(),
                        locale::text(lang, "Assign profile in Windows display settings"),
                        locale::text(
                            lang,
                            "Installs this file and sets it as the Windows profile for this display.",
                        ),
                        locale::text(lang, "The profile for this display is not loaded."),
                    ) {
                        action = Some(WindowAction::Assign {
                            gdi: listed.gdi_device.clone(),
                            device_key: listed.device_key.clone(),
                        });
                    }
                });

                ui.add_space(8.0);
                egui::Frame::group(ui.style())
                    .inner_margin(8)
                    .show(ui, |ui| {
                        ui.allocate_space(egui::vec2(ui.available_width(), 0.0));
                        ui.label(locale::text(lang, "Visual tests"));
                        ui.add(
                            egui::Label::new(locale::text(
                                lang,
                                "This is a visual verification test, not a measurement, not a permanent calibration change. To return to original settings, push the Restore calibration button.",
                            ))
                            .wrap(),
                        );
                        if matches!(display.status.advanced_color, AdvancedColor::On(_)) {
                            ui.colored_label(
                                WARN,
                                locale::text(
                                    lang,
                                    "Advanced Color is on, so the ramp may not drive the picture.",
                                ),
                            );
                        }
                        if let Some(block) = watch_block {
                            ui.colored_label(
                                WARN,
                                format!(
                                    "{} {}.",
                                    locale::text(lang, "The test cannot start,"),
                                    locale::say(lang, block)
                                ),
                            );
                        }
                        let test_block = if let Some(block) = watch_block {
                            format!(
                                "{} {}.",
                                locale::text(lang, "The test cannot start,"),
                                locale::say(lang, block)
                            )
                        } else if !test_ready {
                            locale::text(lang, "The profile has no 256-point calibration table.")
                                .to_string()
                        } else {
                            String::new()
                        };
                        ui.horizontal_wrapped(|ui| {
                            for (test, icon, idle, hover) in [
                                (
                                    displays::VisualTest::Linear,
                                    icons::EYE_SLASH,
                                    locale::text(lang, "Remove calibration"),
                                    locale::text(
                                        lang,
                                        "Temporarily shows the picture without the calibration curve, so you can compare it by eye.",
                                    ),
                                ),
                                (
                                    displays::VisualTest::Swapped,
                                    icons::SWAP,
                                    locale::text(lang, "Weak red"),
                                    locale::text(
                                        lang,
                                        "Temporarily pulls the red channel down, so a changed picture is easy to notice. Green and blue stay calibrated.",
                                    ),
                                ),
                                (
                                    displays::VisualTest::Inverted,
                                    icons::CIRCLE_HALF,
                                    locale::text(lang, "Dimmed."),
                                    locale::text(
                                        lang,
                                        "Temporarily darkens the calibrated picture, so you can see that the curve changed.",
                                    ),
                                ),
                            ] {
                                let active = active_test == Some(test);
                                let label = if active_test.is_some() {
                                    locale::text(lang, "Restore calibration")
                                } else {
                                    idle
                                };
                                let hover = if active_test.is_some() {
                                    locale::text(
                                        lang,
                                        "Puts the profile calibration back on this display.",
                                    )
                                } else {
                                    hover
                                };
                                let icon = if active { icon.fill() } else { icon.regular() };
                                if test_button(
                                    ui,
                                    test_ready && watch_block.is_none(),
                                    active,
                                    icon,
                                    label,
                                    hover,
                                    &test_block,
                                ) {
                                    action = Some(WindowAction::Visual {
                                        gdi: listed.gdi_device.clone(),
                                        device_key: listed.device_key.clone(),
                                        test,
                                    });
                                }
                            }
                        });
                        match active_test {
                            Some(test) => {
                                ui.colored_label(BAD, locale::say(lang, test.running_label()));
                            }
                            None => {
                                ui.colored_label(
                                    MUTED,
                                    locale::text(lang, "No visual test applied."),
                                );
                            }
                        }
                    });

                if let Some(note) = note.filter(|note| note.gdi == listed.gdi_device)
                    && !note.text.is_empty()
                    && !visual_status_note(&note.text)
                {
                    let text = locale::say(lang, &note.text);
                    if note.bad {
                        ui.colored_label(BAD, text);
                    } else {
                        ui.label(text);
                    }
                }

                egui::CollapsingHeader::new(locale::text(lang, "Technical details"))
                    .id_salt(&listed.device_key)
                    .show(ui, |ui| {
                        show_details(ui, display, lang);
                    });
            });
    });
    ui.add_space(8.0);
    action
}

fn draw_calibration(ui: &mut egui::Ui, display: &BoundDisplay, lang: Lang) {
    let (status, _) = calibration_status(display, None, lang);
    match &display.status.ramp {
        RampVerdict::Match => {
            status_value(ui, icons::CHECK_CIRCLE.fill(), Some(GOOD), &status);
        }
        RampVerdict::MatchQuantized { .. } => {
            egui::Frame::new()
                .fill(GOOD_FILL)
                .inner_margin(8)
                .corner_radius(4)
                .show(ui, |ui| {
                    status_value(ui, icons::CHECK_CIRCLE.fill(), Some(GOOD), &status);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(locale::text(
                                lang,
                                "Driver returns 8 bits only, but after rounding the calibration curve is considered matching.",
                            ))
                            .size(12.0)
                            .color(GOOD),
                        )
                        .wrap(),
                    );
                });
        }
        RampVerdict::Mismatch { .. } => {
            status_value(ui, icons::WARNING.fill(), Some(BAD), &status);
        }
        RampVerdict::Unreadable(_) => {
            status_value(ui, icons::WARNING.fill(), Some(BAD), &status);
        }
        RampVerdict::Skipped(_) => {
            status_value(ui, icons::INFO.regular(), None, &status);
        }
    }
}

fn status_value(ui: &mut egui::Ui, icon: egui::RichText, color: Option<Color32>, text: &str) {
    ui.horizontal_wrapped(|ui| match color {
        Some(color) => {
            ui.label(icon.color(color));
            ui.add(egui::Label::new(egui::RichText::new(text).color(color)).wrap());
        }
        None => {
            ui.label(icon);
            ui.add(egui::Label::new(text).wrap());
        }
    });
}

fn profile_status(display: &BoundDisplay, lang: Lang) -> (String, Option<Color32>, egui::RichText) {
    match &display.association {
        Some(Association::Same { .. }) => (
            locale::text(lang, "Windows is using this profile").to_string(),
            Some(GOOD),
            icons::CHECK.fill(),
        ),
        Some(association) if association.bad() => (
            locale::say(lang, &association.label()),
            Some(BAD),
            icons::WARNING.fill(),
        ),
        Some(association) => (
            locale::say(lang, &association.label()),
            None,
            icons::LINK.regular(),
        ),
        None => (
            locale::text(lang, "Assignment is loading.").to_string(),
            None,
            icons::LINK.regular(),
        ),
    }
}

fn mode_label(color: AdvancedColor, lang: Lang) -> &'static str {
    match color {
        AdvancedColor::Off => "SDR",
        AdvancedColor::On("HDR") => "HDR",
        AdvancedColor::On("ACM") => "ACM",
        AdvancedColor::On(_) => "Advanced Color",
        AdvancedColor::Unknown => locale::text(lang, "mode unknown"),
    }
}

pub fn display_title(listed: &displays::ListedDisplay, names: &HashMap<String, String>) -> String {
    names
        .get(&listed.device_key)
        .map(String::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(&listed.name)
        .to_string()
}

pub fn tray_fact(
    display: &BoundDisplay,
    names: &HashMap<String, String>,
    visual_test: Option<displays::VisualTest>,
    lang: Lang,
) -> TrayFact {
    let listed = &display.status.listed;
    let (status, tone) = calibration_status(display, visual_test, lang);
    TrayFact {
        name: display_title(listed, names),
        mode: mode_line(listed, display.status.advanced_color, lang),
        status,
        tone,
    }
}

pub fn calibration_status(
    display: &BoundDisplay,
    visual_test: Option<displays::VisualTest>,
    lang: Lang,
) -> (String, StatusTone) {
    if let Some(test) = visual_test {
        return (locale::say(lang, test.running_label()), StatusTone::Bad);
    }
    match &display.status.ramp {
        RampVerdict::Match => (
            locale::text(lang, "Matches profile.").to_string(),
            StatusTone::Good,
        ),
        RampVerdict::MatchQuantized { .. } => (
            locale::text(lang, "Matches profile after 8-bit rounding.").to_string(),
            StatusTone::Good,
        ),
        RampVerdict::Mismatch { .. } => (
            locale::text(lang, "Does not match profile!").to_string(),
            StatusTone::Bad,
        ),
        RampVerdict::Unreadable(error) => (locale::say(lang, error), StatusTone::Bad),
        RampVerdict::Skipped(reason) => (locale::say(lang, reason), StatusTone::Warn),
    }
}

pub fn mode_line(listed: &displays::ListedDisplay, color: AdvancedColor, lang: Lang) -> String {
    let mut parts = vec![
        format!(
            "{}×{}\u{a0}px",
            if listed.mode_width > 0 {
                listed.mode_width
            } else {
                listed.width
            },
            if listed.mode_height > 0 {
                listed.mode_height
            } else {
                listed.height
            }
        ),
        mode_label(color, lang).to_string(),
    ];
    if listed.bits_per_channel > 0 {
        parts.push(format!(
            "{} {}",
            listed.bits_per_channel,
            locale::text(lang, "bit")
        ));
    }
    if listed.refresh_hz > 0 {
        parts.push(format!("{}\u{a0}Hz", listed.refresh_hz));
    }
    parts.join(" · ")
}

fn display_number(gdi: &str) -> String {
    gdi.rsplit("DISPLAY")
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or("?")
        .to_string()
}

fn file_name(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
}

fn action_button(
    ui: &mut egui::Ui,
    enabled: bool,
    icon: egui::RichText,
    label: &str,
    hover: &str,
    disabled: &str,
) -> bool {
    let response = ui.add_enabled(enabled, egui::Button::new((icon, label)));
    let clicked = enabled && response.clicked();
    if enabled {
        response.on_hover_text(hover);
    } else {
        response.on_disabled_hover_text(disabled);
    }
    clicked
}

fn visual_status_note(text: &str) -> bool {
    text == "No visual test applied."
        || text == displays::VisualTest::Linear.running_label()
        || text == displays::VisualTest::Swapped.running_label()
        || text == displays::VisualTest::Inverted.running_label()
}

fn channel_detail(lang: Lang, name: &str, channel: &displays::ChannelMismatch) -> String {
    if channel.differing == 0 {
        format!("{name}: {}", locale::text(lang, "match"))
    } else {
        format!(
            "{name}: {}, {} {} {} {}",
            displays::point_count(lang, channel.differing as u16),
            locale::text(lang, "largest deviation"),
            channel.max_abs,
            locale::text(lang, "at point"),
            channel.max_at
        )
    }
}

fn test_button(
    ui: &mut egui::Ui,
    enabled: bool,
    active: bool,
    icon: egui::RichText,
    label: &str,
    hover: &str,
    disabled: &str,
) -> bool {
    let response = ui.add_enabled(enabled, egui::Button::selectable(active, (icon, label)));
    let clicked = enabled && response.clicked();
    if enabled {
        response.on_hover_text(hover);
    } else {
        response.on_disabled_hover_text(disabled);
    }
    clicked
}

fn show_details(ui: &mut egui::Ui, display: &BoundDisplay, lang: Lang) {
    let listed = &display.status.listed;
    egui::Grid::new("details")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            detail_row(
                ui,
                locale::text(lang, "GDI device"),
                &listed.gdi_device,
                false,
            );
            detail_row(
                ui,
                "Device key",
                if listed.device_key.is_empty() {
                    locale::text(lang, "missing")
                } else {
                    &listed.device_key
                },
                true,
            );
            detail_row(
                ui,
                locale::text(lang, "Area"),
                &format!(
                    "{}×{} @ {}, {}",
                    listed.width, listed.height, listed.left, listed.top
                ),
                false,
            );
            detail_row(
                ui,
                "Advanced Color",
                &display.status.advanced_color.label_in(lang),
                false,
            );
            detail_row(
                ui,
                "HDR",
                &display.status.advanced_color.hdr_label_in(lang),
                false,
            );
            if let Some(path) = &display.working_path {
                detail_row(ui, locale::text(lang, "Path"), path, true);
            }
            if let Some(Ok(info)) = &display.profile {
                detail_row(
                    ui,
                    locale::text(lang, "Size"),
                    &format!("{} B", info.byte_len),
                    false,
                );
                detail_row(
                    ui,
                    "Profile ID",
                    &icc::format_profile_id(&info.profile_id),
                    true,
                );
                detail_row(
                    ui,
                    locale::text(lang, "Calibration table"),
                    &info.vcgt.summary_in(lang),
                    false,
                );
            }
        });
    match &display.status.ramp {
        RampVerdict::Match => {
            ui.label(locale::text(lang, "Matches profile."));
        }
        RampVerdict::MatchQuantized { max_abs } => {
            ui.label(locale::text(lang, "Matches profile after 8-bit rounding."));
            ui.add(
                egui::Label::new(
                    egui::RichText::new(locale::text(
                        lang,
                        "Driver returns 8 bits only, but after rounding the calibration curve is considered matching.",
                    ))
                    .size(12.0),
                )
                .wrap(),
            );
            ui.label(format!(
                "{} {max_abs}.",
                locale::text(lang, "Largest difference after rounding")
            ));
        }
        RampVerdict::Mismatch { channels } => {
            ui.label(locale::text(lang, "Mismatch:"));
            for (name, channel) in ["R", "G", "B"].into_iter().zip(channels) {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(channel_detail(lang, name, channel)).monospace(),
                    )
                    .wrap(),
                );
            }
        }
        RampVerdict::Unreadable(_) | RampVerdict::Skipped(_) => {}
    }
}

fn draw_settings(ctx: &egui::Context, view: &mut WindowView<'_>) -> Option<WindowAction> {
    let lang = view.lang;
    let mut painted = None;
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("huerig-settings"),
        egui::ViewportBuilder::default()
            .with_title(locale::text(lang, "Settings"))
            .with_inner_size([560.0, 960.0])
            .with_min_inner_size([420.0, 420.0]),
        |ui, _class| {
            painted = paint_settings(ui, view);
        },
    );
    painted
}

pub fn paint_settings(ui: &mut egui::Ui, view: &mut WindowView<'_>) -> Option<WindowAction> {
    let lang = view.lang;
    let mut action = None;
    let mut cancel = false;
    if ui.input(|input| input.viewport().close_requested()) {
        cancel = true;
    }
    egui::Panel::bottom("settings-actions")
        .frame(
            egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(12, 12)),
        )
        .show(ui, |ui| {
            ui.add_space(4.0);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 32.0),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    if ui
                        .add(
                            egui::Button::new((icons::CHECK.regular(), locale::text(lang, "Save")))
                                .fill(ACCENT)
                                .min_size(egui::vec2(96.0, 28.0)),
                        )
                        .clicked()
                    {
                        action = Some(WindowAction::SaveSettings);
                    }
                    if ui
                        .add(
                            egui::Button::new((icons::X.regular(), locale::text(lang, "Cancel")))
                                .min_size(egui::vec2(96.0, 28.0)),
                        )
                        .clicked()
                    {
                        cancel = true;
                    }
                },
            );
            ui.add_space(4.0);
        });
    egui::CentralPanel::default().show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(icons::TRANSLATE.regular().color(ACCENT));
                            ui.heading(locale::text(lang, "Language"));
                        });
                        ui.add_space(4.0);
                        let language_label = ui.label(locale::text(lang, "Language"));
                        egui::ComboBox::from_id_salt("settings-language")
                            .selected_text(view.lang_draft.native_name())
                            .width(ui.available_width())
                            .wrap_mode(egui::TextWrapMode::Extend)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    view.lang_draft,
                                    Lang::En,
                                    Lang::En.native_name(),
                                );
                                ui.selectable_value(
                                    view.lang_draft,
                                    Lang::Cs,
                                    Lang::Cs.native_name(),
                                );
                            })
                            .response
                            .labelled_by(language_label.id);

                        ui.add_space(16.0);
                        ui.separator();
                        ui.add_space(12.0);
                        ui.checkbox(
                            view.run_at_startup_draft,
                            locale::text(lang, "Run on Windows startup"),
                        );

                        ui.add_space(16.0);
                        ui.separator();
                        ui.add_space(12.0);
                        let interval_label =
                            ui.label(locale::text(lang, "Calibration check interval (seconds)"));
                        ui.add(
                            egui::TextEdit::singleline(view.watch_seconds_draft)
                                .desired_width(80.0),
                        )
                        .labelled_by(interval_label.id);

                        ui.add_space(16.0);
                        ui.separator();
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.label(icons::MONITOR.regular().color(ACCENT));
                            ui.heading(locale::text(lang, "Status bar icons"));
                        });
                        ui.add_space(4.0);
                        ui.radio_value(
                            view.tray_mode_draft,
                            locale::TrayMode::Single,
                            locale::text(lang, "Single status bar icon"),
                        );
                        ui.radio_value(
                            view.tray_mode_draft,
                            locale::TrayMode::PerDisplay,
                            locale::text(lang, "Per-display status bar icons"),
                        );
                        if *view.tray_mode_draft == locale::TrayMode::PerDisplay {
                            ui.add_space(8.0);
                            match view.displays {
                                Some(Ok(displays)) if !displays.is_empty() => {
                                    for display in displays {
                                        let listed = &display.status.listed;
                                        let custom = view
                                            .names
                                            .get(&listed.device_key)
                                            .map(String::as_str)
                                            .filter(|name| !name.is_empty());
                                        let label = custom.unwrap_or(&listed.name);
                                        let checked = view
                                            .tray_icons_draft
                                            .entry(listed.device_key.clone())
                                            .or_insert(true);
                                        ui.checkbox(
                                            checked,
                                            format!(
                                                "{} ({})",
                                                label,
                                                locale::text(
                                                    lang,
                                                    "Show a status bar icon for this display"
                                                )
                                            ),
                                        );
                                    }
                                }
                                Some(Ok(_)) => {
                                    ui.label(locale::text(lang, "No attached display."));
                                }
                                Some(Err(error)) => {
                                    ui.colored_label(BAD, error);
                                }
                                None => {
                                    ui.label(locale::text(lang, "Displays load with the window."));
                                }
                            }
                        }

                        ui.add_space(16.0);
                        ui.separator();
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.label(icons::TEXT_T.regular().color(ACCENT));
                            ui.heading(locale::text(lang, "Display names"));
                        });
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(locale::text(
                                lang,
                                "Leave a name empty to keep the name Windows reports.",
                            ))
                            .wrap(),
                        );
                        ui.add_space(8.0);

                        match view.displays {
                            Some(Ok(displays)) if !displays.is_empty() => {
                                for display in displays {
                                    let listed = &display.status.listed;
                                    ui.push_id(&listed.device_key, |ui| {
                                        egui::Frame::group(ui.style())
                                            .inner_margin(8)
                                            .show(ui, |ui| {
                                                ui.allocate_space(egui::vec2(
                                                    ui.available_width(),
                                                    0.0,
                                                ));
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.label(icons::MONITOR.regular());
                                                    ui.strong(&listed.name);
                                                    if listed.primary {
                                                        ui.weak(format!(
                                                            "[{}]",
                                                            locale::text(lang, "primary")
                                                        ));
                                                    }
                                                });
                                                ui.weak(&listed.gdi_device);
                                                ui.add_space(4.0);
                                                let label =
                                                    ui.label(locale::text(lang, "Custom name"));
                                                let draft = view
                                                    .name_drafts
                                                    .entry(listed.device_key.clone())
                                                    .or_default();
                                                ui.add(
                                                    egui::TextEdit::singleline(draft)
                                                        .desired_width(ui.available_width())
                                                        .hint_text(&listed.name),
                                                )
                                                .labelled_by(label.id);
                                            });
                                    });
                                    ui.add_space(8.0);
                                }
                            }
                            Some(Ok(_)) => {
                                ui.label(locale::text(lang, "No attached display."));
                            }
                            Some(Err(error)) => {
                                ui.colored_label(BAD, error);
                            }
                            None => {
                                ui.label(locale::text(lang, "Displays load with the window."));
                            }
                        }

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(12.0);
                        ui.heading(locale::text(lang, "Exceptions"));
                        ui.add_space(4.0);
                        let exceptions_label = ui.add(
                            egui::Label::new(locale::text(
                                lang,
                                "While a listed process is running, Huerig leaves the display ramp alone. A line ending with reset sets the image without calibration until that process exits. Write one process name per line.",
                            ))
                            .wrap(),
                        );
                        ui.add(
                            egui::TextEdit::multiline(view.exceptions_draft)
                                .desired_width(ui.available_width())
                                .desired_rows(8),
                        )
                        .labelled_by(exceptions_label.id);
                        ui.add_space(8.0);
                        if ui
                            .button(locale::text(lang, "Add default processes"))
                            .clicked()
                        {
                            action = Some(WindowAction::AddDefaultProcesses);
                        }
                    });
            });
    if cancel {
        Some(WindowAction::CancelSettings)
    } else {
        action
    }
}

fn draw_identify(
    ctx: &egui::Context,
    lang: Lang,
    displays: &[BoundDisplay],
    names: &HashMap<String, String>,
) -> bool {
    let ppp = ctx.pixels_per_point().max(0.1);
    let mut dismiss = false;
    for display in displays {
        let listed = &display.status.listed;
        let number = display_number(&listed.gdi_device);
        let title = names
            .get(&listed.device_key)
            .filter(|name| !name.is_empty())
            .cloned()
            .unwrap_or_else(|| listed.name.clone());
        let mode = mode_line(listed, display.status.advanced_color, lang);
        let overlay = egui::vec2(840.0, 504.0);
        let margin = 24.0;
        let monitor_left = listed.left as f32 / ppp;
        let monitor_top = listed.top as f32 / ppp;
        let x = (monitor_left + listed.width as f32 / ppp - overlay.x - margin).max(monitor_left);
        let y = (monitor_top + listed.height as f32 / ppp - overlay.y - margin).max(monitor_top);
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(("identify", &listed.gdi_device)),
            egui::ViewportBuilder::default()
                .with_title(format!("Identify {number}"))
                .with_decorations(false)
                .with_resizable(false)
                .with_always_on_top()
                .with_taskbar(false)
                .with_inner_size(overlay)
                .with_position([x, y]),
            |ui, _class| {
                ui.painter()
                    .rect_filled(ui.max_rect(), 24.0, Color32::from_rgb(0x1e, 0x1e, 0x1e));
                ui.vertical_centered(|ui| {
                    ui.add_space(36.0);
                    ui.label(
                        egui::RichText::new(&number)
                            .size(216.0)
                            .color(ACCENT)
                            .strong(),
                    );
                    ui.label(egui::RichText::new(&title).size(42.0).strong());
                    ui.label(egui::RichText::new(&mode).size(36.0));
                    ui.add_space(24.0);
                });
                if ui.input(|input| input.pointer.any_click()) {
                    dismiss = true;
                }
            },
        );
    }
    dismiss
}

fn detail_row(ui: &mut egui::Ui, label: &str, value: &str, copy: bool) {
    ui.label(label);
    ui.add(
        egui::Label::new(egui::RichText::new(value).monospace())
            .wrap()
            .selectable(copy),
    );
    ui.end_row();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::displays::{DisplayStatus, ListedDisplay};
    use crate::icc::Vcgt;
    use crate::watch::{Mark, Tone};
    use egui_kittest::kittest::Queryable;

    fn table_vcgt() -> Vcgt {
        let samples = (0..3)
            .map(|_| (0..256).map(|index| (index * 257) as u16).collect())
            .collect();
        Vcgt::Table {
            channels: 3,
            entry_count: 256,
            entry_size: 2,
            samples,
        }
    }

    fn display(
        name: &str,
        gdi: &str,
        key: &str,
        primary: bool,
        ramp: RampVerdict,
        association: Association,
    ) -> BoundDisplay {
        BoundDisplay {
            status: DisplayStatus {
                listed: ListedDisplay {
                    name: name.to_string(),
                    gdi_device: gdi.to_string(),
                    device_key: key.to_string(),
                    primary,
                    left: 0,
                    top: 0,
                    width: 3840,
                    height: 2160,
                    mode_width: 3840,
                    mode_height: 2160,
                    bits_per_channel: 8,
                    refresh_hz: 60,
                },
                advanced_color: AdvancedColor::Off,
                ramp,
            },
            profile: Some(Ok(ProfileInfo {
                path: format!(r"C:\Windows\System32\spool\drivers\color\{name}.icm"),
                byte_len: 654548,
                profile_id: [0x11; 16],
                description: format!("{name} XYZLUT+MTX"),
                vcgt: table_vcgt(),
            })),
            working_path: Some(format!(
                r"C:\Windows\System32\spool\drivers\color\{name}.icm"
            )),
            choice_note: None,
            association: Some(association),
        }
    }

    struct Picture {
        watch: WatchStatus,
        displays: Result<Vec<BoundDisplay>, String>,
        visual_tests: HashMap<String, displays::VisualTest>,
        watch_block: Option<String>,
        lang: Lang,
        names: HashMap<String, String>,
        settings_open: bool,
        name_drafts: HashMap<String, String>,
        lang_draft: Lang,
        exceptions_draft: String,
        run_at_startup_draft: bool,
        tray_mode_draft: locale::TrayMode,
        tray_icons_draft: HashMap<String, bool>,
        watch_seconds_draft: String,
        identify: bool,
    }

    impl Picture {
        fn two_displays() -> Self {
            Self {
                watch: WatchStatus {
                    text: "Calibrations applied.".to_string(),
                    tone: Tone::Good,
                    mark: Mark::Applied,
                },
                displays: Ok({
                    let mut displays = vec![
                        display(
                            "LG ULTRAFINE",
                            r"\\.\DISPLAY1",
                            "DISPLAY\\GSM\\0002",
                            true,
                            RampVerdict::Match,
                            Association::Same {
                                path: r"C:\Windows\System32\spool\drivers\color\LG ULTRAFINE.icm"
                                    .to_string(),
                            },
                        ),
                        display(
                            "LG Ultra HD",
                            r"\\.\DISPLAY2",
                            "DISPLAY\\GSM\\0003",
                            false,
                            RampVerdict::MatchQuantized { max_abs: 128 },
                            Association::Other {
                                path: r"C:\Windows\System32\spool\drivers\color\jiny.icm"
                                    .to_string(),
                            },
                        ),
                    ];
                    displays[1].status.listed.left = 440;
                    displays
                }),
                visual_tests: HashMap::new(),
                watch_block: None,
                lang: Lang::En,
                names: HashMap::new(),
                settings_open: false,
                name_drafts: HashMap::new(),
                lang_draft: Lang::En,
                exceptions_draft: "flux.exe\ndccw.exe".to_string(),
                run_at_startup_draft: false,
                tray_mode_draft: locale::TrayMode::Single,
                tray_icons_draft: HashMap::new(),
                watch_seconds_draft: "5".to_string(),
                identify: false,
            }
        }

        fn paused() -> Self {
            let mut picture = Self::two_displays();
            picture.watch = WatchStatus {
                text: "Calibration not applied, blocked by process: flux.exe".to_string(),
                tone: Tone::Warn,
                mark: Mark::Process,
            };
            picture.watch_block = Some("flux.exe".to_string());
            picture
        }

        fn named() -> Self {
            let mut picture = Self::two_displays();
            picture
                .names
                .insert("DISPLAY\\GSM\\0002".to_string(), "Desk".to_string());
            picture
        }
    }

    fn harness(picture: Picture) -> egui_kittest::Harness<'static, Picture> {
        egui_kittest::Harness::builder()
            .with_size(egui::vec2(960.0, 1100.0))
            .with_pixels_per_point(1.0)
            .with_theme(egui::Theme::Dark)
            .with_context_setup(|ctx| {
                let mut fonts = egui::FontDefinitions::default();
                egui_phosphor_icons::add_fonts(&mut fonts);
                ctx.set_fonts(fonts);
                apply_theme(ctx);
            })
            .build_ui_state(
                |ui, picture| {
                    let action = {
                        let mut view = WindowView {
                            tray_error: None,
                            watch: &picture.watch,
                            displays: Some(&picture.displays),
                            note: None,
                            visual_tests: &picture.visual_tests,
                            watch_block: picture.watch_block.as_deref(),
                            lang: picture.lang,
                            names: &picture.names,
                            settings_open: &mut picture.settings_open,
                            name_drafts: &mut picture.name_drafts,
                            lang_draft: &mut picture.lang_draft,
                            exceptions_draft: &mut picture.exceptions_draft,
                            run_at_startup_draft: &mut picture.run_at_startup_draft,
                            tray_mode_draft: &mut picture.tray_mode_draft,
                            tray_icons_draft: &mut picture.tray_icons_draft,
                            watch_seconds_draft: &mut picture.watch_seconds_draft,
                            identify: picture.identify,
                        };
                        draw_window_fitted(ui, &mut view).0
                    };
                    match action {
                        Some(WindowAction::Visual {
                            device_key, test, ..
                        }) => {
                            if picture.visual_tests.contains_key(&device_key) {
                                picture.visual_tests.remove(&device_key);
                            } else {
                                picture.visual_tests.insert(device_key, test);
                            }
                        }
                        Some(WindowAction::OpenSettings) => {
                            picture.settings_open = true;
                            picture.lang_draft = picture.lang;
                            if let Ok(displays) = &picture.displays {
                                for display in displays {
                                    let key = display.status.listed.device_key.clone();
                                    picture.name_drafts.entry(key.clone()).or_insert_with(|| {
                                        picture.names.get(&key).cloned().unwrap_or_default()
                                    });
                                }
                            }
                        }
                        Some(WindowAction::SaveSettings) => {
                            picture.lang = picture.lang_draft;
                        }
                        Some(WindowAction::CancelSettings) => {
                            picture.settings_open = false;
                        }
                        Some(WindowAction::AddDefaultProcesses) => {
                            let lines = locale::exceptions_from_text(&picture.exceptions_draft);
                            picture.exceptions_draft = locale::exceptions_text(
                                &crate::watch::add_missing_defaults(&lines),
                            );
                        }
                        Some(WindowAction::Identify) => picture.identify = true,
                        Some(WindowAction::DismissIdentify) => picture.identify = false,
                        _ => {}
                    }
                },
                picture,
            )
    }

    #[test]
    fn overview_collapsed() {
        let mut harness = harness(Picture::two_displays());
        harness.run();
        harness.snapshot("overview_collapsed");
    }

    #[test]
    fn details_open() {
        let mut harness = harness(Picture::two_displays());
        harness
            .get_all_by_label("Technical details")
            .next()
            .unwrap()
            .click();
        harness.run();
        harness.snapshot("details_open");
    }

    #[test]
    fn visual_test_on() {
        let mut harness = harness(Picture::two_displays());
        harness
            .get_all_by_label_contains("Remove calibration")
            .next()
            .unwrap()
            .click();
        harness.run();
        harness.snapshot("visual_test_on");
    }

    #[test]
    fn watch_paused() {
        let mut harness = harness(Picture::paused());
        harness.run();
        harness.snapshot("watch_paused");
    }

    #[test]
    fn custom_name_on_card() {
        let mut harness = harness(Picture::named());
        harness.run();
        harness.snapshot("custom_name_on_card");
    }

    #[test]
    fn settings_open() {
        let mut harness = harness(Picture::two_displays());
        harness.set_size(egui::vec2(1000.0, 1600.0));
        harness.get_by_label_contains("Settings").click();
        harness.run();
        harness.get_by_label_contains("Add default processes");
        harness.get_by_label_contains("Run on Windows startup");
        harness.get_by_label_contains("Calibration check interval (seconds)");
        harness.get_by_label_contains("Single status bar icon");
        harness.get_by_label_contains("Save");
        harness.get_by_label_contains("Cancel");
        harness.snapshot("settings_open");
    }

    #[test]
    fn identify_overlays() {
        let mut harness = harness(Picture::two_displays());
        harness
            .get_all_by_label_contains("Identify")
            .next()
            .unwrap()
            .click();
        harness.run();
        harness.snapshot("identify_overlays");
    }
}
