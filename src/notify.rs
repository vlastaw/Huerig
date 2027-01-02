//! Windows toast notifications. Identity, XML, and the worker live here.
//!
//! Callers fill [`Notice`]. This module does not choose language.

use std::collections::VecDeque;
use std::fs;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use image::imageops::FilterType;
use image::{ImageFormat, Rgba, RgbaImage};
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
use windows::Win32::Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IPersistFile,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{IShellLinkW, SetCurrentProcessExplicitAppUserModelID, ShellLink};
use windows::core::{GUID, HSTRING, Interface, PCWSTR};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, REG_SZ, RegCloseKey, RegCreateKeyW, RegSetValueExW,
};

const AUMID: &str = "Vlasta.Huerig";
const DISPLAY_NAME: &str = "Huerig";
const TOAST_GROUP: &str = "Huerig";
const ICON_PNG: &[u8] = include_bytes!("../assets/icon.png");
const LOGO_SIZE: u32 = 96;
const LOGO_SCALE: u32 = 4;
const ERROR_RGB: [u8; 3] = [220, 80, 70];
const WARN_RGB: [u8; 3] = [220, 170, 70];
const OK_RGB: [u8; 3] = [80, 170, 110];
const QUEUE_CAP: usize = 32;
const LIVE_CAP: usize = 8;
const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);
const PKEY_APPUSERMODEL_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
    pid: 5,
};

/// How long the toast stays on screen. Warn and Error use the longer Windows duration.
/// The large toast picture follows this type: a green check, an amber warning, or a red cross.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Info,
    Warn,
    Error,
}

impl Kind {
    fn logo_name(self) -> &'static str {
        match self {
            Self::Info => "toast_ok.png",
            Self::Warn => "toast_warn.png",
            Self::Error => "toast_error.png",
        }
    }
}

/// One toast. Title and body are already localized by the caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    pub tag: Option<String>,
    pub kind: Kind,
}

enum Job {
    Show(Notice),
    Stop,
}

struct Hub {
    jobs: SyncSender<Job>,
    clicks: Mutex<Receiver<()>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

static HUB: OnceLock<Hub> = OnceLock::new();

/// Bind the process identity and start the notify worker. Failures are logged.
pub fn start() {
    let _ = HUB.get_or_init(|| {
        if let Err(error) = set_aumid() {
            eprintln!("Notify identity failed: {error}");
        }
        let (jobs, job_rx) = mpsc::sync_channel(QUEUE_CAP);
        let (click_tx, clicks) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("huerig-notify".to_string())
            .spawn(move || worker_loop(job_rx, click_tx))
            .ok();
        if worker.is_none() {
            eprintln!("Notify worker thread failed to start");
        }
        Hub {
            jobs,
            clicks: Mutex::new(clicks),
            worker: Mutex::new(worker),
        }
    });
}

/// Queue a toast. Never waits on Windows. A full or dead queue is logged.
pub fn show(notice: Notice) {
    let Some(hub) = HUB.get() else {
        eprintln!("Notify worker is not running");
        return;
    };
    match hub.jobs.try_send(Job::Show(notice)) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) => eprintln!("Notify queue is full"),
        Err(TrySendError::Disconnected(_)) => eprintln!("Notify worker is not running"),
    }
}

/// True when a toast was clicked since the last poll.
pub fn poll_click() -> bool {
    let Some(hub) = HUB.get() else {
        return false;
    };
    let Ok(clicks) = hub.clicks.lock() else {
        return false;
    };
    let mut clicked = false;
    while clicks.try_recv().is_ok() {
        clicked = true;
    }
    clicked
}

/// Stop the worker. Failures are ignored.
pub fn shutdown() {
    let Some(hub) = HUB.get() else {
        return;
    };
    match hub.jobs.try_send(Job::Stop) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) => eprintln!("Notify queue is full"),
        Err(TrySendError::Disconnected(_)) => eprintln!("Notify worker is not running"),
    }
    let Ok(mut worker) = hub.worker.lock() else {
        return;
    };
    if let Some(handle) = worker.take() {
        let started = std::time::Instant::now();
        while !handle.is_finished() && started.elapsed() < SHUTDOWN_WAIT {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

fn worker_loop(jobs: Receiver<Job>, clicks: mpsc::Sender<()>) {
    let com = ComGuard::enter();
    if com.is_none() {
        eprintln!("Notify COM failed to start");
    }
    if let Err(error) = register_identity() {
        eprintln!("Notify identity failed: {error}");
    }
    let mut live = VecDeque::new();
    loop {
        match jobs.recv() {
            Ok(Job::Show(notice)) => {
                if cfg!(test) {
                    let _ = toast_xml(&notice);
                    continue;
                }
                let clicks = clicks.clone();
                let shown = catch_unwind(AssertUnwindSafe(|| show_toast(&notice, clicks)));
                match shown {
                    Ok(Ok(toast)) => {
                        live.push_back(toast);
                        while live.len() > LIVE_CAP {
                            live.pop_front();
                        }
                    }
                    Ok(Err(error)) => eprintln!("Notify toast failed: {error}"),
                    Err(_) => eprintln!("Notify toast panicked"),
                }
            }
            Ok(Job::Stop) | Err(_) => break,
        }
    }
}

fn show_toast(notice: &Notice, clicks: mpsc::Sender<()>) -> Result<ToastNotification, String> {
    let xml = toast_xml(notice);
    let document =
        XmlDocument::new().map_err(|error| format!("cannot create toast xml: {error}"))?;
    document
        .LoadXml(&HSTRING::from(xml))
        .map_err(|error| format!("cannot load toast xml: {error}"))?;
    let toast = ToastNotification::CreateToastNotification(&document)
        .map_err(|error| format!("cannot create toast: {error}"))?;
    if let Some(tag) = notice.tag.as_deref().filter(|tag| !tag.is_empty()) {
        toast
            .SetTag(&HSTRING::from(tag))
            .map_err(|error| format!("cannot set toast tag: {error}"))?;
        toast
            .SetGroup(&HSTRING::from(TOAST_GROUP))
            .map_err(|error| format!("cannot set toast group: {error}"))?;
    }
    toast
        .Activated(&TypedEventHandler::new(move |_, _| {
            let _ = clicks.send(());
            Ok(())
        }))
        .map_err(|error| format!("cannot watch toast click: {error}"))?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))
        .map_err(|error| format!("cannot create toast notifier: {error}"))?;
    notifier
        .Show(&toast)
        .map_err(|error| format!("cannot show toast: {error}"))?;
    Ok(toast)
}

fn toast_xml(notice: &Notice) -> String {
    let duration = match notice.kind {
        Kind::Info => "",
        Kind::Warn | Kind::Error => " duration=\"long\"",
    };
    let title = xml_escape(&notice.title);
    let body = xml_escape(&notice.body);
    let logo = xml_escape(&file_uri(&kind_icon_path(notice.kind)));
    format!(
        "<toast{duration}><visual><binding template=\"ToastGeneric\"><image placement=\"appLogoOverride\" src=\"{logo}\"/><text>{title}</text><text>{body}</text></binding></visual></toast>"
    )
}

fn xml_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file:///");
    for ch in path.display().to_string().chars() {
        match ch {
            '\\' => uri.push('/'),
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '_' | '.' | '/' | ':' => uri.push(ch),
            _ => {
                let mut buf = [0u8; 4];
                for byte in ch.encode_utf8(&mut buf).as_bytes() {
                    uri.push_str(&format!("%{byte:02X}"));
                }
            }
        }
    }
    uri
}

fn register_identity() -> Result<(), String> {
    if cfg!(test) {
        return Ok(());
    }
    write_icons()?;
    write_app_id_key()?;
    write_shortcut()?;
    Ok(())
}

fn set_aumid() -> Result<(), String> {
    let wide = wide(AUMID);
    // SAFETY: `wide` is a nul-terminated UTF-16 AppUserModelID that stays alive for the call.
    unsafe { SetCurrentProcessExplicitAppUserModelID(PCWSTR(wide.as_ptr())) }
        .map_err(|error| format!("cannot set AppUserModelID: {error}"))
}

fn write_icons() -> Result<(), String> {
    write_bytes(&icon_path(), ICON_PNG)?;
    for kind in [Kind::Info, Kind::Warn, Kind::Error] {
        write_bytes(&kind_icon_path(kind), &kind_png(kind)?)?;
    }
    Ok(())
}

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create Huerig folder: {error}"))?;
    }
    if fs::read(path).ok().as_deref() == Some(bytes) {
        return Ok(());
    }
    fs::write(path, bytes).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

fn kind_png(kind: Kind) -> Result<Vec<u8>, String> {
    let canvas = LOGO_SIZE * LOGO_SCALE;
    let mut image = RgbaImage::from_pixel(canvas, canvas, Rgba([0, 0, 0, 0]));
    match kind {
        Kind::Info => draw_check(&mut image, OK_RGB),
        Kind::Warn => draw_warning(&mut image, WARN_RGB),
        Kind::Error => draw_cross(&mut image, ERROR_RGB),
    }
    let scaled = image::imageops::resize(&image, LOGO_SIZE, LOGO_SIZE, FilterType::Triangle);
    let mut png = Cursor::new(Vec::new());
    scaled
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|error| format!("cannot encode toast icon: {error}"))?;
    Ok(png.into_inner())
}

fn draw_cross(image: &mut RgbaImage, rgb: [u8; 3]) {
    let size = image.width() as f32;
    let inset = size * 0.22;
    let radius = size * 0.075;
    stroke_line(image, inset, inset, size - inset, size - inset, radius, rgb);
    stroke_line(image, size - inset, inset, inset, size - inset, radius, rgb);
}

fn draw_check(image: &mut RgbaImage, rgb: [u8; 3]) {
    let size = image.width() as f32;
    let radius = size * 0.075;
    stroke_line(
        image,
        size * 0.20,
        size * 0.52,
        size * 0.42,
        size * 0.74,
        radius,
        rgb,
    );
    stroke_line(
        image,
        size * 0.42,
        size * 0.74,
        size * 0.80,
        size * 0.28,
        radius,
        rgb,
    );
}

fn draw_warning(image: &mut RgbaImage, rgb: [u8; 3]) {
    let size = image.width() as f32;
    let radius = size * 0.055;
    let top = (size * 0.50, size * 0.16);
    let left = (size * 0.16, size * 0.82);
    let right = (size * 0.84, size * 0.82);
    stroke_line(image, top.0, top.1, left.0, left.1, radius, rgb);
    stroke_line(image, left.0, left.1, right.0, right.1, radius, rgb);
    stroke_line(image, right.0, right.1, top.0, top.1, radius, rgb);
    stroke_line(
        image,
        size * 0.50,
        size * 0.38,
        size * 0.50,
        size * 0.58,
        radius,
        rgb,
    );
    stamp_disk(image, size * 0.50, size * 0.70, radius, rgb);
}

fn stroke_line(
    image: &mut RgbaImage,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    radius: f32,
    rgb: [u8; 3],
) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let steps = dx.hypot(dy).ceil().max(1.0) as u32;
    for step in 0..=steps {
        let t = step as f32 / steps as f32;
        stamp_disk(image, x0 + dx * t, y0 + dy * t, radius, rgb);
    }
}

fn stamp_disk(image: &mut RgbaImage, cx: f32, cy: f32, radius: f32, rgb: [u8; 3]) {
    let min_x = (cx - radius - 1.0).floor().max(0.0) as u32;
    let min_y = (cy - radius - 1.0).floor().max(0.0) as u32;
    let max_x = (cx + radius + 1.0).ceil().min(image.width() as f32 - 1.0) as u32;
    let max_y = (cy + radius + 1.0).ceil().min(image.height() as f32 - 1.0) as u32;
    let radius_sq = radius * radius;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            if dx * dx + dy * dy <= radius_sq {
                image.put_pixel(x, y, Rgba([rgb[0], rgb[1], rgb[2], 255]));
            }
        }
    }
}

fn write_app_id_key() -> Result<(), String> {
    let subkey = registry_subkey();
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `subkey` is a nul-terminated UTF-16 path, and `key` is a valid out pointer.
    let created = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, wide(&subkey).as_ptr(), &mut key) };
    if created != ERROR_SUCCESS {
        return Err(format!("cannot open the AppUserModelId key ({created})"));
    }
    let key = OwnedKey(key);
    let display = set_sz(key.0, "DisplayName", DISPLAY_NAME);
    let icon = set_sz(key.0, "IconUri", &icon_path().display().to_string());
    display?;
    icon
}

struct OwnedKey(HKEY);

impl Drop for OwnedKey {
    fn drop(&mut self) {
        // SAFETY: `self.0` was opened by RegCreateKeyW and has not been closed yet.
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

fn set_sz(key: HKEY, name: &str, value: &str) -> Result<(), String> {
    let mut wide_value: Vec<u16> = value.encode_utf16().collect();
    wide_value.push(0);
    let bytes = wide_value.len() * 2;
    // SAFETY: `key` is an open registry handle, `name` and `wide_value` are nul-terminated UTF-16,
    // and `bytes` is the exact size of `wide_value`.
    let status = unsafe {
        RegSetValueExW(
            key,
            wide(name).as_ptr(),
            0,
            REG_SZ,
            wide_value.as_ptr().cast(),
            bytes as u32,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("cannot write {name} ({status})"))
    }
}

fn write_shortcut() -> Result<(), String> {
    let exe =
        std::env::current_exe().map_err(|error| format!("cannot find huerig.exe: {error}"))?;
    let shortcut = shortcut_path();
    if let Some(parent) = shortcut.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create the Start Menu folder: {error}"))?;
    }
    if shortcut_points_to(&shortcut, &exe) {
        return Ok(());
    }
    // SAFETY: COM is initialized on this worker thread, and ShellLink is a registered in-proc class.
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(|error| format!("cannot create the Start Menu shortcut: {error}"))?;
    let exe_wide = wide(&exe.display().to_string());
    // SAFETY: `exe_wide` is a nul-terminated UTF-16 path that stays alive for the call.
    unsafe { link.SetPath(PCWSTR(exe_wide.as_ptr())) }
        .map_err(|error| format!("cannot set the shortcut path: {error}"))?;
    if let Some(dir) = exe.parent() {
        let dir_wide = wide(&dir.display().to_string());
        // SAFETY: `dir_wide` is a nul-terminated UTF-16 path that stays alive for the call.
        unsafe { link.SetWorkingDirectory(PCWSTR(dir_wide.as_ptr())) }
            .map_err(|error| format!("cannot set the shortcut folder: {error}"))?;
    }
    let name_wide = wide(DISPLAY_NAME);
    // SAFETY: `name_wide` is a nul-terminated UTF-16 string that stays alive for the call.
    unsafe { link.SetDescription(PCWSTR(name_wide.as_ptr())) }
        .map_err(|error| format!("cannot set the shortcut name: {error}"))?;
    // SAFETY: `exe_wide` is a nul-terminated UTF-16 path, and index 0 is the exe icon.
    unsafe { link.SetIconLocation(PCWSTR(exe_wide.as_ptr()), 0) }
        .map_err(|error| format!("cannot set the shortcut icon: {error}"))?;
    let store: IPropertyStore = link
        .cast()
        .map_err(|error| format!("cannot open shortcut properties: {error}"))?;
    let app_id = PROPVARIANT::from(AUMID);
    // SAFETY: `store` is the shortcut property store, and `app_id` lives for the call.
    unsafe { store.SetValue(&PKEY_APPUSERMODEL_ID, &app_id) }
        .map_err(|error| format!("cannot set shortcut AppUserModelID: {error}"))?;
    // SAFETY: `store` is the same live shortcut property store.
    unsafe { store.Commit() }
        .map_err(|error| format!("cannot save shortcut properties: {error}"))?;
    let persist: IPersistFile = link
        .cast()
        .map_err(|error| format!("cannot save the Start Menu shortcut: {error}"))?;
    let shortcut_wide = wide(&shortcut.display().to_string());
    // SAFETY: `shortcut_wide` is a nul-terminated UTF-16 path that stays alive for the call.
    unsafe { persist.Save(PCWSTR(shortcut_wide.as_ptr()), true) }
        .map_err(|error| format!("cannot write the Start Menu shortcut: {error}"))?;
    Ok(())
}

fn shortcut_points_to(shortcut: &Path, exe: &Path) -> bool {
    let Ok(bytes) = fs::read(shortcut) else {
        return false;
    };
    let needle: Vec<u8> = exe
        .display()
        .to_string()
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    !needle.is_empty() && bytes.windows(needle.len()).any(|window| window == needle)
}

fn aumid() -> &'static str {
    AUMID
}

fn appdata_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn icon_path() -> PathBuf {
    appdata_dir().join("Huerig").join("icon.png")
}

fn kind_icon_path(kind: Kind) -> PathBuf {
    appdata_dir().join("Huerig").join(kind.logo_name())
}

fn shortcut_path() -> PathBuf {
    appdata_dir()
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join("Huerig.lnk")
}

fn registry_subkey() -> String {
    format!(r"Software\Classes\AppUserModelId\{}", aumid())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

struct ComGuard {
    uninit_com: bool,
    uninit_winrt: bool,
}

impl ComGuard {
    fn enter() -> Option<Self> {
        // SAFETY: this worker thread initializes WinRT once and later uninitializes it in Drop.
        let winrt = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let uninit_winrt = winrt.is_ok();
        if let Err(error) = &winrt
            && error.code() != RPC_E_CHANGED_MODE
        {
            eprintln!("Notify WinRT failed: {error}");
        }
        // SAFETY: this worker thread initializes COM once and later uninitializes it in Drop.
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let uninit_com = com.is_ok();
        if com.is_err() && com != RPC_E_CHANGED_MODE {
            return None;
        }
        Some(Self {
            uninit_com,
            uninit_winrt,
        })
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninit_com {
            // SAFETY: this thread successfully called CoInitializeEx and has not uninitialized yet.
            unsafe { CoUninitialize() };
        }
        if self.uninit_winrt {
            // SAFETY: this thread successfully called RoInitialize and has not uninitialized yet.
            unsafe { RoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notice(kind: Kind) -> Notice {
        Notice {
            title: "Huerig".to_string(),
            body: "Ramp restored".to_string(),
            tag: Some("ramp".to_string()),
            kind,
        }
    }

    #[test]
    fn xml_has_title_body_logo_and_escapes() {
        let xml = toast_xml(&Notice {
            title: "A & B <C>".to_string(),
            body: "x > y & z".to_string(),
            tag: None,
            kind: Kind::Info,
        });
        assert!(xml.contains("<text>A &amp; B &lt;C&gt;</text>"));
        assert!(xml.contains("<text>x &gt; y &amp; z</text>"));
        assert!(xml.contains("placement=\"appLogoOverride\""));
        assert!(!xml.contains("hint-crop=\"circle\""));
        assert!(xml.contains("toast_ok.png"));
        assert!(!xml.contains("duration=\"long\""));
    }

    #[test]
    fn toast_logo_follows_the_notice_kind() {
        assert!(toast_xml(&notice(Kind::Info)).contains("toast_ok.png"));
        assert!(toast_xml(&notice(Kind::Warn)).contains("toast_warn.png"));
        assert!(toast_xml(&notice(Kind::Error)).contains("toast_error.png"));
        for kind in [Kind::Info, Kind::Warn, Kind::Error] {
            let png = kind_png(kind).expect("toast icon");
            let image = image::load_from_memory(&png)
                .expect("toast icon png")
                .into_rgba8();
            assert_eq!(image.width(), LOGO_SIZE);
            assert_eq!(image.height(), LOGO_SIZE);
            assert!(image.pixels().any(|pixel| pixel[3] > 0));
        }
    }

    #[test]
    fn warn_and_error_use_long_duration() {
        assert!(toast_xml(&notice(Kind::Warn)).contains("duration=\"long\""));
        assert!(toast_xml(&notice(Kind::Error)).contains("duration=\"long\""));
        assert!(!toast_xml(&notice(Kind::Info)).contains("duration=\"long\""));
    }

    #[test]
    fn file_uri_escapes_reserved_and_non_ascii_path_chars() {
        let uri = file_uri(Path::new(
            r"C:\Users\Jan Novák\AppData\Roaming\Huerig\toast_ok.png",
        ));
        assert!(uri.starts_with("file:///C:/Users/Jan%20Nov"));
        assert!(uri.contains("%C3%A1"));
        assert!(uri.ends_with("/Huerig/toast_ok.png"));
        assert_eq!(
            file_uri(Path::new(r"C:\Temp\#100%\Huerig\toast_ok.png")),
            "file:///C:/Temp/%23100%25/Huerig/toast_ok.png"
        );
        assert_eq!(
            file_uri(Path::new(r"C:\Temp\what?\Huerig\toast_ok.png")),
            "file:///C:/Temp/what%3F/Huerig/toast_ok.png"
        );
    }

    #[test]
    fn identity_paths_stay_under_appdata() {
        assert_eq!(aumid(), "Vlasta.Huerig");
        assert_eq!(
            registry_subkey(),
            r"Software\Classes\AppUserModelId\Vlasta.Huerig"
        );
        let icon = icon_path();
        let shortcut = shortcut_path();
        assert!(icon.ends_with(Path::new("Huerig").join("icon.png")));
        assert!(kind_icon_path(Kind::Error).ends_with(Path::new("Huerig").join("toast_error.png")));
        assert!(shortcut.ends_with(Path::new("Start Menu").join("Programs").join("Huerig.lnk")));
    }

    #[test]
    fn show_before_start_and_after_stop_does_not_panic() {
        show(notice(Kind::Info));
        start();
        shutdown();
        show(notice(Kind::Warn));
        assert!(!poll_click());
    }
}
