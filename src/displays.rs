//! Attached displays, a comparison of the GDI gamma ramp to `vcgt`, and a one-shot
//! write of that ramp when the curves differ.

use std::ptr;

use windows_sys::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
    QueryDisplayConfig,
};
use windows_sys::Win32::Foundation::{
    ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, GetLastError, LPARAM, RECT,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateDCW, DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICE_ATTACHED, DISPLAY_DEVICEW, DeleteDC,
    EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
    MONITORINFOEXW,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_BINARY, REG_SZ, RegCloseKey, RegEnumKeyExW,
    RegOpenKeyExW, RegQueryValueExW,
};
use windows_sys::Win32::UI::ColorSystem::GetDeviceGammaRamp;

use crate::icc::{self, Vcgt};

const MONITORINFOF_PRIMARY: u32 = 1;
const ADVANCED_COLOR_ENABLED_BIT: u32 = 0x2;
const GET_ADVANCED_COLOR_INFO_2: i32 = 15;
const COLOR_MODE_SDR: u32 = 0;
const COLOR_MODE_WCG: u32 = 1;
const COLOR_MODE_HDR: u32 = 2;
const RAMP_LEN: usize = 256;

/// One GDI output and the monitor Windows currently presents as active on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedDisplay {
    pub name: String,
    pub gdi_device: String,
    pub device_key: String,
    pub primary: bool,
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    /// Work area of this monitor, without the taskbar. Pixels.
    pub work_left: i32,
    pub work_top: i32,
    pub work_width: i32,
    pub work_height: i32,
    /// Current mode width in pixels. 0 when the mode query failed.
    pub mode_width: i32,
    /// Current mode height in pixels. 0 when the mode query failed.
    pub mode_height: i32,
    /// Bits in one colour channel, from the advanced-colour query. 0 when unknown.
    pub bits_per_channel: u32,
    /// Current refresh rate in Hz. 0 when unknown.
    pub refresh_hz: u32,
}

/// HDR or Auto Color Management. Either one means the GDI ramp does not drive the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvancedColor {
    Off,
    /// `detail` is "HDR", "ACM", or another mode name. Empty when only the older bit is known.
    On(&'static str),
    Unknown,
}

impl AdvancedColor {
    pub fn label_in(self, lang: crate::locale::Lang) -> String {
        match self {
            Self::Off => crate::locale::text(lang, "off").to_string(),
            Self::On("") => {
                crate::locale::text(lang, "on, the ramp does not drive the picture").to_string()
            }
            Self::On(detail) => format!(
                "{} ({detail})",
                crate::locale::text(lang, "on, the ramp does not drive the picture")
            ),
            Self::Unknown => crate::locale::text(lang, "unknown").to_string(),
        }
    }

    pub fn hdr_label_in(self, lang: crate::locale::Lang) -> String {
        match self {
            Self::On("HDR") => {
                crate::locale::text(lang, "on, the ramp does not drive the picture").to_string()
            }
            Self::Off | Self::On("ACM") => crate::locale::text(lang, "off").to_string(),
            Self::On(_) | Self::Unknown => crate::locale::text(lang, "unknown").to_string(),
        }
    }
}

/// How far one ramp channel is from the profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelMismatch {
    pub differing: usize,
    pub max_abs: u16,
    pub max_at: usize,
}

/// Result of reading the ramp and, when the profile allows it, comparing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RampVerdict {
    Match,
    /// The driver returned the curve rounded onto 8-bit steps (`n * 257`).
    MatchQuantized {
        max_abs: u16,
    },
    Mismatch {
        channels: [ChannelMismatch; 3],
    },
    Unreadable(String),
    Skipped(String),
}

impl RampVerdict {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn summary_in(&self, lang: crate::locale::Lang) -> String {
        match self {
            Self::Match => crate::locale::text(lang, "Matches profile.").to_string(),
            Self::MatchQuantized { max_abs } => format!(
                "{}\n{}\n{} {max_abs}.",
                crate::locale::text(lang, "Matches profile after 8-bit rounding."),
                crate::locale::text(
                    lang,
                    "Driver returns 8 bits only, but after rounding the calibration curve is considered matching."
                ),
                crate::locale::text(lang, "Largest difference after rounding")
            ),
            Self::Mismatch { channels } => {
                let lines = ["R", "G", "B"]
                    .into_iter()
                    .zip(channels)
                    .map(|(name, channel)| {
                        if channel.differing == 0 {
                            format!("{name}: {}", crate::locale::text(lang, "match"))
                        } else {
                            format!(
                                "{name}: {}, {} {} {} {}",
                                point_count(lang, channel.differing as u16),
                                crate::locale::text(lang, "largest deviation"),
                                channel.max_abs,
                                crate::locale::text(lang, "at point"),
                                channel.max_at
                            )
                        }
                    });
                std::iter::once(crate::locale::text(lang, "mismatch").to_string())
                    .chain(lines)
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            Self::Unreadable(error) | Self::Skipped(error) => error.clone(),
        }
    }
}

/// What the window shows for one display. Built by reading, never by writing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayStatus {
    pub listed: ListedDisplay,
    pub advanced_color: AdvancedColor,
    pub ramp: RampVerdict,
}

/// Expand a table `vcgt` into the 3×256×16-bit ramp Windows stores.
///
/// An 8-bit sample becomes `sample * 257`, which is `round(sample / 255 * 65535)`.
/// One or two channels are repeated the way DisplayCAL pads the table to RGB.
/// A formula, a missing tag, or a length other than 256 is not comparable.
pub fn expected_ramp(vcgt: &Vcgt) -> Result<[[u16; RAMP_LEN]; 3], String> {
    let Vcgt::Table {
        channels,
        entry_count,
        entry_size,
        samples,
    } = vcgt
    else {
        return Err(match vcgt {
            Vcgt::Formula { .. } => "vcgt is a formula, the ramp is not compared".to_string(),
            Vcgt::Missing => "the profile has no vcgt".to_string(),
            Vcgt::Table { .. } => unreachable!("table is handled above"),
        });
    };
    if *entry_count != RAMP_LEN as u16 {
        return Err("vcgt does not have 256 points, Windows keeps a 256-point ramp".to_string());
    }
    if *channels == 0 || samples.len() < *channels as usize {
        return Err("the vcgt table has no channel".to_string());
    }
    let mut ramp = [[0u16; RAMP_LEN]; 3];
    for channel in 0..3 {
        let source = if channel < *channels as usize {
            channel
        } else {
            0
        };
        for (index, sample) in samples[source].iter().enumerate() {
            ramp[channel][index] = scale_sample(*sample, *entry_size);
        }
    }
    Ok(ramp)
}

/// A real mismatch and an 8-bit rounding both get one write of the full curve.
#[cfg_attr(not(test), allow(dead_code))]
pub fn ramp_needs_write(verdict: &RampVerdict) -> bool {
    ramp_needs_write_kept(verdict, false)
}

/// After the one full write, an 8-bit curve that the driver kept is left alone.
pub fn ramp_needs_write_kept(verdict: &RampVerdict, quantized_kept: bool) -> bool {
    match verdict {
        RampVerdict::Mismatch { .. } => true,
        RampVerdict::MatchQuantized { .. } => !quantized_kept,
        _ => false,
    }
}

/// Confirmed HDR: GDI writes are undefined. ACM: the ramp does not drive the picture.
pub fn hdr_blocks_writes(color: AdvancedColor) -> bool {
    matches!(color, AdvancedColor::On("HDR"))
}

pub fn auto_writes_blocked(color: AdvancedColor) -> bool {
    matches!(color, AdvancedColor::On(_))
}

pub fn curve_token(ramp: &[[u16; RAMP_LEN]; 3]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for channel in ramp {
        for sample in channel {
            hash ^= u64::from(*sample);
            hash = hash.wrapping_mul(0x100_0000_01b3);
        }
    }
    hash
}

/// After a write, an exact curve and an 8-bit curve that the driver kept are both success.
pub fn ramp_held(verdict: &RampVerdict) -> bool {
    matches!(
        verdict,
        RampVerdict::Match | RampVerdict::MatchQuantized { .. }
    )
}

pub fn compare_ramp(expected: &[[u16; RAMP_LEN]; 3], actual: &[[u16; RAMP_LEN]; 3]) -> RampVerdict {
    let channels = [0, 1, 2].map(|channel| channel_mismatch(&expected[channel], &actual[channel]));
    if channels.iter().all(|channel| channel.differing == 0) {
        return RampVerdict::Match;
    }
    if let Some(max_abs) = eight_bit_match(expected, actual) {
        return RampVerdict::MatchQuantized { max_abs };
    }
    RampVerdict::Mismatch { channels }
}

/// Enumerate real monitors and compare each ramp to that display's `vcgt`.
///
/// `vcgt_for` receives the device key. `None` means this display has no profile
/// to compare. An error is shown as a skipped comparison.
#[cfg_attr(not(test), allow(dead_code))]
pub fn inspect_displays(
    vcgt_for: impl Fn(&str) -> Result<Option<Vcgt>, String>,
) -> Result<Vec<DisplayStatus>, String> {
    inspect_listed(list_displays()?, vcgt_for)
}

/// Same comparison as `inspect_displays`, using a snapshot already listed in this check.
pub fn inspect_listed(
    listed: Vec<ListedDisplay>,
    vcgt_for: impl Fn(&str) -> Result<Option<Vcgt>, String>,
) -> Result<Vec<DisplayStatus>, String> {
    let color = advanced_color_by_device();
    let mut status = Vec::new();
    for mut listed in listed {
        let found = color
            .iter()
            .find(|(device, _, _)| device.eq_ignore_ascii_case(&listed.gdi_device));
        let advanced_color = found
            .map(|(_, color, _)| *color)
            .unwrap_or(AdvancedColor::Unknown);
        if let Some((_, _, bits)) = found
            && *bits > 0
        {
            listed.bits_per_channel = *bits;
        }
        let ramp = match read_ramp(&listed.gdi_device) {
            Err(error) => RampVerdict::Unreadable(error),
            Ok(actual) => match vcgt_for(&listed.device_key) {
                Err(error) => RampVerdict::Skipped(error),
                Ok(None) => RampVerdict::Skipped("profile is not loaded".to_string()),
                Ok(Some(vcgt)) => match expected_ramp(&vcgt) {
                    Err(error) => RampVerdict::Skipped(error),
                    Ok(want) => compare_ramp(&want, &actual),
                },
            },
        };
        status.push(DisplayStatus {
            listed,
            advanced_color,
            ramp,
        });
    }
    Ok(status)
}

pub fn list_displays() -> Result<Vec<ListedDisplay>, String> {
    let mut listed = Vec::new();
    for monitor in enumerate_monitors()? {
        let children = child_devices(&monitor.gdi_device);
        let active = active_child(&children);
        let edid_name = active.and_then(|device| edid_monitor_name(&device.id));
        let name = edid_name
            .filter(|name| !name.is_empty())
            .or_else(|| {
                active
                    .map(|device| device.name.clone())
                    .filter(|name| !name.is_empty())
            })
            .unwrap_or_else(|| monitor.gdi_device.clone());
        let device_key = active.map(|device| device.key.clone()).unwrap_or_default();
        let (bits_per_channel, refresh_hz, mode_width, mode_height) =
            current_mode(&monitor.gdi_device);
        listed.push(ListedDisplay {
            name,
            gdi_device: monitor.gdi_device,
            device_key,
            primary: monitor.primary,
            left: monitor.left,
            top: monitor.top,
            width: monitor.width,
            height: monitor.height,
            work_left: monitor.work_left,
            work_top: monitor.work_top,
            work_width: monitor.work_width,
            work_height: monitor.work_height,
            mode_width,
            mode_height,
            bits_per_channel,
            refresh_hz,
        });
    }
    Ok(listed)
}

struct ChildDevice {
    name: String,
    key: String,
    id: String,
    state: u32,
}

struct MonitorInfo {
    gdi_device: String,
    primary: bool,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    work_left: i32,
    work_top: i32,
    work_width: i32,
    work_height: i32,
}

/// Scale of the monitor that contains this physical point. 1.0 when DPI is unknown.
pub fn monitor_scale_at(x: i32, y: i32) -> f32 {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
    use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

    let point = POINT { x, y };
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_null() {
        return 1.0;
    }
    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    let ok = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    if ok != 0 || dpi_x == 0 {
        1.0
    } else {
        dpi_x as f32 / 96.0
    }
}

/// System DPI scale. 1.0 when the query fails.
pub fn system_scale() -> f32 {
    let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForSystem() };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

/// Work area of the primary monitor, without the taskbar. Pixels.
pub fn primary_work_area() -> Option<(i32, i32)> {
    let monitors = enumerate_monitors().ok()?;
    let primary = monitors
        .iter()
        .find(|monitor| monitor.primary)
        .or(monitors.first())?;
    if primary.work_width > 0 && primary.work_height > 0 {
        Some((primary.work_width, primary.work_height))
    } else {
        None
    }
}

fn active_child(devices: &[ChildDevice]) -> Option<&ChildDevice> {
    devices.iter().find(|device| {
        device.state & DISPLAY_DEVICE_ACTIVE != 0
            && (devices.len() == 1 || device.state & DISPLAY_DEVICE_ATTACHED != 0)
    })
}

fn enumerate_monitors() -> Result<Vec<MonitorInfo>, String> {
    let mut handles = Vec::new();
    let ok = unsafe {
        EnumDisplayMonitors(
            ptr::null_mut(),
            ptr::null(),
            Some(collect_monitor),
            &mut handles as *mut Vec<HMONITOR> as LPARAM,
        )
    };
    if ok == 0 {
        return Err(format!("EnumDisplayMonitors failed ({})", unsafe {
            GetLastError()
        }));
    }

    let mut monitors = Vec::new();
    for handle in handles {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let ok = unsafe {
            GetMonitorInfoW(handle, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO)
        };
        if ok == 0 {
            continue;
        }
        let gdi_device = wide_to_string(&info.szDevice);
        if gdi_device.starts_with(r"\\.\DISPLAYV") || gdi_device == "WinDisc" {
            continue;
        }
        let primary = info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0;
        let rect = info.monitorInfo.rcMonitor;
        let work = info.monitorInfo.rcWork;
        monitors.push(MonitorInfo {
            gdi_device,
            primary,
            left: rect.left,
            top: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
            work_left: work.left,
            work_top: work.top,
            work_width: work.right - work.left,
            work_height: work.bottom - work.top,
        });
    }
    Ok(monitors)
}

unsafe extern "system" fn collect_monitor(
    monitor: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    data: LPARAM,
) -> i32 {
    if data != 0 {
        unsafe {
            // SAFETY: EnumDisplayMonitors passes the Vec<HMONITOR> pointer given to enumerate_monitors.
            let list = &mut *(data as *mut Vec<HMONITOR>);
            list.push(monitor);
        }
    }
    1
}

fn child_devices(gdi_device: &str) -> Vec<ChildDevice> {
    let name = to_wide(gdi_device);
    let mut devices = Vec::new();
    for index in 0..16 {
        let mut device = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..DISPLAY_DEVICEW::default()
        };
        let ok = unsafe { EnumDisplayDevicesW(name.as_ptr(), index, &mut device, 0) };
        if ok == 0 {
            break;
        }
        devices.push(ChildDevice {
            name: wide_to_string(&device.DeviceString),
            key: wide_to_string(&device.DeviceKey),
            id: wide_to_string(&device.DeviceID),
            state: device.StateFlags,
        });
    }
    devices
}

/// Identity ramp Windows uses for "no calibration": sample `i` is `i * 257`.
pub fn linear_ramp() -> [[u16; RAMP_LEN]; 3] {
    let mut ramp = [[0u16; RAMP_LEN]; 3];
    for index in 0..RAMP_LEN {
        let sample = (index as u16).saturating_mul(257);
        ramp[0][index] = sample;
        ramp[1][index] = sample;
        ramp[2][index] = sample;
    }
    ramp
}

/// Write `vcgt` once when the current ramp is not the full curve, then read it back.
pub fn apply_ramp_kept(
    gdi_device: &str,
    vcgt: &Vcgt,
    quantized_kept: bool,
) -> Result<AppliedRamp, String> {
    let expected = expected_ramp(vcgt)?;
    apply_curve(
        gdi_device,
        &expected,
        quantized_kept,
        "after the write the ramp still does not match vcgt",
    )
}

/// Write a linear ramp once, while a reset exception is running.
pub fn apply_linear_kept(gdi_device: &str, quantized_kept: bool) -> Result<AppliedRamp, String> {
    apply_curve(
        gdi_device,
        &linear_ramp(),
        quantized_kept,
        "after the write the linear ramp does not match",
    )
}

pub fn apply_saved_ramp(
    gdi_device: &str,
    ramp: &[[u16; RAMP_LEN]; 3],
) -> Result<RampWrite, String> {
    apply_curve(
        gdi_device,
        ramp,
        false,
        "after the write the saved ramp does not match",
    )
    .map(|applied| applied.write)
}

pub fn current_ramp(gdi_device: &str) -> Result<[[u16; RAMP_LEN]; 3], String> {
    read_ramp(gdi_device)
}

/// A temporary ramp the user turns on to see the difference by eye.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualTest {
    Linear,
    Swapped,
    Inverted,
}

impl VisualTest {
    pub fn running_label(self) -> &'static str {
        match self {
            Self::Linear => "Visual test ON: Display image in default, calibration not loaded.",
            Self::Swapped => {
                "Visual test ON: Red channel tuned down, calibration shifted on purpose."
            }
            Self::Inverted => "Visual test ON: Image dimmed, calibration shifted on purpose.",
        }
    }
}

/// Lowest sample Windows still accepts at this index.
/// SetDeviceGammaRamp rejects any entry more than 32768 away from `i * 257`.
/// 32000 leaves a margin under that limit.
fn windows_floor(index: usize) -> u16 {
    ((index as u32) * 257).saturating_sub(32_000) as u16
}

fn raise_to_floor(ramp: &mut [[u16; RAMP_LEN]; 3]) {
    for channel in ramp {
        for index in 0..RAMP_LEN {
            channel[index] = channel[index].max(windows_floor(index));
            if index > 0 && channel[index] <= channel[index - 1] {
                channel[index] = channel[index - 1].saturating_add(1);
            }
        }
    }
}

/// Red pulled down to the lowest curve Windows accepts. Green and blue stay calibrated.
/// A full red/blue swap is invisible here, and a zero red channel is rejected.
pub fn swapped_ramp(calibrated: &[[u16; RAMP_LEN]; 3]) -> [[u16; RAMP_LEN]; 3] {
    let mut ramp = *calibrated;
    for index in 0..RAMP_LEN {
        ramp[0][index] = windows_floor(index);
    }
    raise_to_floor(&mut ramp);
    ramp
}

/// Each calibrated sample halved, then lifted to the Windows floor.
/// A true invert falls, and a quarter-brightness ramp leaves the allowed band.
pub fn inverted_ramp(calibrated: &[[u16; RAMP_LEN]; 3]) -> [[u16; RAMP_LEN]; 3] {
    let mut ramp = *calibrated;
    for channel in &mut ramp {
        for sample in channel {
            *sample /= 2;
        }
    }
    raise_to_floor(&mut ramp);
    ramp
}

pub fn visual_ramp(test: VisualTest, vcgt: &Vcgt) -> Result<[[u16; RAMP_LEN]; 3], String> {
    match test {
        VisualTest::Linear => Ok(linear_ramp()),
        VisualTest::Swapped => Ok(swapped_ramp(&expected_ramp(vcgt)?)),
        VisualTest::Inverted => Ok(inverted_ramp(&expected_ramp(vcgt)?)),
    }
}

/// Write one visual-test ramp when the current curve is not already that ramp.
pub fn apply_visual_kept(
    gdi_device: &str,
    test: VisualTest,
    vcgt: &Vcgt,
    quantized_kept: bool,
) -> Result<AppliedRamp, String> {
    let expected = visual_ramp(test, vcgt)?;
    apply_curve(
        gdi_device,
        &expected,
        quantized_kept,
        "after the write the test ramp does not match",
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedRamp {
    pub write: RampWrite,
    pub verdict: RampVerdict,
}

fn apply_curve(
    gdi_device: &str,
    expected: &[[u16; RAMP_LEN]; 3],
    quantized_kept: bool,
    still_wrong: &str,
) -> Result<AppliedRamp, String> {
    let actual = read_ramp(gdi_device)?;
    let before = compare_ramp(expected, &actual);
    if !ramp_needs_write_kept(&before, quantized_kept) {
        return Ok(AppliedRamp {
            write: RampWrite::Already,
            verdict: before,
        });
    }
    write_ramp(gdi_device, expected)?;
    let after = read_ramp(gdi_device)?;
    let verdict = compare_ramp(expected, &after);
    if !ramp_held(&verdict) {
        return Err(still_wrong.to_string());
    }
    Ok(AppliedRamp {
        write: RampWrite::Written,
        verdict,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RampWrite {
    Already,
    Written,
}

impl RampWrite {
    pub fn label(self) -> &'static str {
        match self {
            Self::Already => "Calibration already matches, nothing was written.",
            Self::Written => "Calibration loaded.",
        }
    }
}

fn write_ramp(gdi_device: &str, ramp: &[[u16; RAMP_LEN]; 3]) -> Result<(), String> {
    #[cfg(test)]
    {
        let _ = (gdi_device, ramp);
        panic!("test se pokusil zapsat gamma rampu");
    }
    #[cfg(not(test))]
    {
        let name = to_wide(gdi_device);
        let hdc = unsafe { CreateDCW(name.as_ptr(), ptr::null(), ptr::null(), ptr::null()) };
        if hdc.is_null() {
            return Err(format!("cannot open DC for {gdi_device} ({})", unsafe {
                GetLastError()
            }));
        }
        let ok = unsafe {
            windows_sys::Win32::UI::ColorSystem::SetDeviceGammaRamp(hdc, ramp.as_ptr().cast())
        };
        let error = if ok == 0 {
            Some(unsafe { GetLastError() })
        } else {
            None
        };
        unsafe {
            DeleteDC(hdc);
        }
        match error {
            Some(code) => Err(format!(
                "SetDeviceGammaRamp for {gdi_device} failed ({code})"
            )),
            None => Ok(()),
        }
    }
}

fn read_ramp(gdi_device: &str) -> Result<[[u16; RAMP_LEN]; 3], String> {
    let name = to_wide(gdi_device);
    let hdc = unsafe { CreateDCW(name.as_ptr(), ptr::null(), ptr::null(), ptr::null()) };
    if hdc.is_null() {
        return Err(format!("cannot open DC for {gdi_device} ({})", unsafe {
            GetLastError()
        }));
    }
    let mut ramp = [[0u16; RAMP_LEN]; 3];
    let ok = unsafe { GetDeviceGammaRamp(hdc, ramp.as_mut_ptr().cast()) };
    let error = if ok == 0 {
        Some(unsafe { GetLastError() })
    } else {
        None
    };
    unsafe {
        DeleteDC(hdc);
    }
    match error {
        Some(code) => Err(format!(
            "GetDeviceGammaRamp for {gdi_device} failed ({code})"
        )),
        None => Ok(ramp),
    }
}

pub(crate) fn point_count(lang: crate::locale::Lang, count: u16) -> String {
    if lang == crate::locale::Lang::Cs {
        icc::count_cs(count, "bod se liší", "body se liší", "bodů se liší")
    } else if count == 1 {
        "1 point differs".to_string()
    } else {
        format!("{count} points differ")
    }
}

/// Colour depth and refresh rate of the current mode. Zero means the query failed.
fn current_mode(gdi_device: &str) -> (u32, u32, i32, i32) {
    let name = to_wide(gdi_device);
    let mut mode = windows_sys::Win32::Graphics::Gdi::DEVMODEW {
        dmSize: size_of::<windows_sys::Win32::Graphics::Gdi::DEVMODEW>() as u16,
        ..windows_sys::Win32::Graphics::Gdi::DEVMODEW::default()
    };
    let ok = unsafe {
        windows_sys::Win32::Graphics::Gdi::EnumDisplaySettingsW(
            name.as_ptr(),
            windows_sys::Win32::Graphics::Gdi::ENUM_CURRENT_SETTINGS,
            &mut mode,
        )
    };
    if ok == 0 {
        return (0, 0, 0, 0);
    }
    let bits = match mode.dmBitsPerPel {
        0 => 0,
        // The desktop mode is often 32 bits while the panel itself is 8 or 10.
        32 => 8,
        other => other,
    };
    (
        bits,
        mode.dmDisplayFrequency,
        mode.dmPelsWidth as i32,
        mode.dmPelsHeight as i32,
    )
}

fn advanced_color_by_device() -> Vec<(String, AdvancedColor, u32)> {
    let Some((paths, _)) = query_active_paths() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for path in &paths {
        unsafe {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..DISPLAYCONFIG_SOURCE_DEVICE_NAME::default()
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0 {
                continue;
            }
            let gdi_device = wide_to_string(&source.viewGdiDeviceName);
            let (color, bits) = advanced_color_of_target(path);
            found.push((gdi_device, color, bits));
        }
    }
    found
}

unsafe fn advanced_color_of_target(path: &DISPLAYCONFIG_PATH_INFO) -> (AdvancedColor, u32) {
    let mut info2 = AdvancedColorInfo2 {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: GET_ADVANCED_COLOR_INFO_2,
            size: size_of::<AdvancedColorInfo2>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        value: 0,
        color_encoding: 0,
        bits_per_color_channel: 0,
        active_color_mode: 0,
    };
    if unsafe { DisplayConfigGetDeviceInfo(&mut info2.header) } == 0 {
        let color = match info2.active_color_mode {
            COLOR_MODE_SDR => AdvancedColor::Off,
            COLOR_MODE_WCG => AdvancedColor::On("ACM"),
            COLOR_MODE_HDR => AdvancedColor::On("HDR"),
            _ => AdvancedColor::On(""),
        };
        return (color, info2.bits_per_color_channel);
    }

    let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
            size: size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        ..DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default()
    };
    if unsafe { DisplayConfigGetDeviceInfo(&mut info.header) } != 0 {
        return (AdvancedColor::Unknown, 0);
    }
    let color = if unsafe { info.Anonymous.value } & ADVANCED_COLOR_ENABLED_BIT != 0 {
        AdvancedColor::On("")
    } else {
        AdvancedColor::Off
    };
    (color, info.bitsPerColorChannel)
}

/// Windows 11 22H2 `DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO_2`, which windows-sys 0.61 does not ship.
#[repr(C)]
struct AdvancedColorInfo2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    value: u32,
    color_encoding: i32,
    bits_per_color_channel: u32,
    active_color_mode: u32,
}

fn query_active_paths() -> Option<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    for _ in 0..2 {
        let mut path_count = 0u32;
        let mut mode_count = 0u32;
        if unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
        } != ERROR_SUCCESS
        {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        let paths_ptr = if path_count == 0 {
            ptr::null_mut()
        } else {
            paths.as_mut_ptr()
        };
        let modes_ptr = if mode_count == 0 {
            ptr::null_mut()
        } else {
            modes.as_mut_ptr()
        };
        let status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths_ptr,
                &mut mode_count,
                modes_ptr,
                ptr::null_mut(),
            )
        };
        if status == ERROR_SUCCESS {
            paths.truncate(path_count as usize);
            modes.truncate(mode_count as usize);
            return Some((paths, modes));
        }
        if status != ERROR_INSUFFICIENT_BUFFER {
            return None;
        }
    }
    None
}

fn eight_bit_match(expected: &[[u16; RAMP_LEN]; 3], actual: &[[u16; RAMP_LEN]; 3]) -> Option<u16> {
    let mut max_abs = 0u16;
    for channel in 0..3 {
        for index in 0..RAMP_LEN {
            let want = expected[channel][index];
            let got = actual[channel][index];
            if got % 257 != 0 || round_to_byte_ramp(want) != got {
                return None;
            }
            max_abs = max_abs.max(want.abs_diff(got));
        }
    }
    Some(max_abs)
}

fn round_to_byte_ramp(value: u16) -> u16 {
    let code = (u32::from(value) + 128) / 257;
    (code as u16).saturating_mul(257)
}

fn edid_monitor_name(device_id: &str) -> Option<String> {
    let parts: Vec<&str> = device_id
        .split('\\')
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() < 4 {
        return None;
    }
    let id = parts[1];
    let driver = format!("{}\\{}", parts[parts.len() - 2], parts[parts.len() - 1]);
    let root = RegKey::open(
        HKEY_LOCAL_MACHINE,
        &format!(r"SYSTEM\CurrentControlSet\Enum\DISPLAY\{id}"),
    )?;
    for child in root.subkeys() {
        let Some(instance) = RegKey::open(root.0, &child) else {
            continue;
        };
        if instance
            .query_sz("Driver")
            .is_none_or(|found| !found.eq_ignore_ascii_case(&driver))
        {
            continue;
        }
        let Some(params) = RegKey::open(instance.0, "Device Parameters") else {
            continue;
        };
        let Some(edid) = params.query_binary("EDID") else {
            continue;
        };
        if let Some(name) = monitor_name_from_edid(&edid) {
            return Some(name);
        }
    }
    None
}

fn monitor_name_from_edid(edid: &[u8]) -> Option<String> {
    if edid.len() < 128 {
        return None;
    }
    for offset in [54, 72, 90, 108] {
        if edid[offset] != 0
            || edid[offset + 1] != 0
            || edid[offset + 2] != 0
            || edid[offset + 3] != 0xFC
        {
            continue;
        }
        let text = &edid[offset + 5..offset + 18];
        let end = text
            .iter()
            .position(|byte| *byte == 0x0A || *byte == 0)
            .unwrap_or(text.len());
        let name = String::from_utf8_lossy(&text[..end]).trim().to_string();
        if !name.is_empty() {
            return Some(name);
        }
    }
    None
}

struct RegKey(HKEY);

impl RegKey {
    fn open(parent: HKEY, subkey: &str) -> Option<Self> {
        let mut handle = ptr::null_mut();
        let name = to_wide(subkey);
        let status = unsafe { RegOpenKeyExW(parent, name.as_ptr(), 0, KEY_READ, &mut handle) };
        if status == ERROR_SUCCESS {
            Some(Self(handle))
        } else {
            None
        }
    }

    fn subkeys(&self) -> Vec<String> {
        let mut names = Vec::new();
        for index in 0..256 {
            let mut buffer = [0u16; 256];
            let mut length = buffer.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    self.0,
                    index,
                    buffer.as_mut_ptr(),
                    &mut length,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if status != ERROR_SUCCESS {
                break;
            }
            names.push(String::from_utf16_lossy(&buffer[..length as usize]));
        }
        names
    }

    fn query_sz(&self, name: &str) -> Option<String> {
        let (kind, data) = self.query(name)?;
        if kind != REG_SZ {
            return None;
        }
        let units = data
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect::<Vec<_>>();
        Some(wide_to_string(&units))
    }

    fn query_binary(&self, name: &str) -> Option<Vec<u8>> {
        let (kind, data) = self.query(name)?;
        if kind == REG_BINARY { Some(data) } else { None }
    }

    fn query(&self, name: &str) -> Option<(u32, Vec<u8>)> {
        let value_name = to_wide(name);
        let mut kind = 0u32;
        let mut size = 0u32;
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                value_name.as_ptr(),
                ptr::null(),
                &mut kind,
                ptr::null_mut(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS || size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        let status = unsafe {
            RegQueryValueExW(
                self.0,
                value_name.as_ptr(),
                ptr::null(),
                &mut kind,
                data.as_mut_ptr(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        data.truncate(size as usize);
        Some((kind, data))
    }
}

impl Drop for RegKey {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

fn scale_sample(sample: u16, entry_size: u16) -> u16 {
    if entry_size == 1 {
        sample.saturating_mul(257)
    } else {
        sample
    }
}

fn channel_mismatch(expected: &[u16; RAMP_LEN], actual: &[u16; RAMP_LEN]) -> ChannelMismatch {
    let mut differing = 0;
    let mut max_abs = 0u16;
    let mut max_at = 0;
    for (index, (want, got)) in expected.iter().zip(actual).enumerate() {
        let delta = want.abs_diff(*got);
        if delta != 0 {
            differing += 1;
            if delta > max_abs {
                max_abs = delta;
                max_at = index;
            }
        }
    }
    ChannelMismatch {
        differing,
        max_abs,
        max_at,
    }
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

    fn table(channels: u16, entry_size: u16, samples: Vec<Vec<u16>>) -> Vcgt {
        Vcgt::Table {
            channels,
            entry_count: RAMP_LEN as u16,
            entry_size,
            samples,
        }
    }

    fn monotonic(channel: &[u16; RAMP_LEN]) -> bool {
        channel.windows(2).all(|pair| pair[0] <= pair[1])
    }

    fn max_identity_deviation(ramp: &[[u16; RAMP_LEN]; 3]) -> [u32; 3] {
        let mut max = [0u32; 3];
        for (channel, slot) in ramp.iter().zip(max.iter_mut()) {
            for (index, sample) in channel.iter().enumerate() {
                let identity = (index as u32) * 257;
                let deviation = (*sample as u32).abs_diff(identity);
                if deviation > *slot {
                    *slot = deviation;
                }
            }
        }
        max
    }

    #[test]
    fn scales_eight_bit_samples_to_the_windows_ramp() {
        let samples = vec![(0..RAMP_LEN as u16).map(|sample| sample.min(255)).collect()];
        let ramp = expected_ramp(&table(1, 1, samples)).expect("ramp");
        assert_eq!(ramp[0][0], 0);
        assert_eq!(ramp[0][1], 257);
        assert_eq!(ramp[0][255], 65535);
        assert_eq!(ramp[0], ramp[1]);
        assert_eq!(ramp[1], ramp[2]);
    }

    #[test]
    fn sixteen_bit_table_is_copied_and_compared() {
        let mut samples = vec![vec![0u16; RAMP_LEN]; 3];
        for (index, sample) in samples[0].iter_mut().enumerate() {
            *sample = (index as u32 * 257) as u16;
        }
        samples[1] = samples[0].clone();
        samples[2] = samples[0].clone();
        let expected = expected_ramp(&table(3, 2, samples)).expect("ramp");
        assert_eq!(compare_ramp(&expected, &expected), RampVerdict::Match);

        let mut actual = expected;
        actual[1][10] = actual[1][10].saturating_add(12);
        actual[1][11] = actual[1][11].saturating_add(4);
        match compare_ramp(&expected, &actual) {
            RampVerdict::Mismatch { channels } => {
                assert_eq!(channels[0].differing, 0);
                assert_eq!(channels[1].differing, 2);
                assert_eq!(channels[1].max_abs, 12);
                assert_eq!(channels[1].max_at, 10);
                assert_eq!(channels[2].differing, 0);
            }
            other => panic!("expected mismatch, got {other:?}"),
        }
    }

    #[test]
    fn visual_test_ramps_leave_the_calibrated_curve() {
        let linear = linear_ramp();
        assert_eq!(linear[0][0], 0);
        assert_eq!(linear[1][1], 257);
        assert_eq!(linear[2][255], 65535);

        let near_linear = linear_ramp();
        let swapped = swapped_ramp(&near_linear);
        assert!(swapped[0][255] < near_linear[0][255] / 2 + 2000);
        assert_eq!(swapped[1], near_linear[1]);
        assert_eq!(swapped[2], near_linear[2]);
        assert!(monotonic(&swapped[0]));
        assert!(
            max_identity_deviation(&swapped)
                .iter()
                .all(|dev| *dev <= 32_768)
        );
        assert!(ramp_needs_write(&compare_ramp(&near_linear, &swapped)));

        let inverted = inverted_ramp(&near_linear);
        assert!(inverted[1][255] < near_linear[1][255]);
        assert!(inverted[1][255] >= 32_768);
        assert!(monotonic(&inverted[0]) && monotonic(&inverted[1]) && monotonic(&inverted[2]));
        assert!(
            max_identity_deviation(&inverted)
                .iter()
                .all(|dev| *dev <= 32_768)
        );
        assert!(ramp_needs_write(&compare_ramp(&near_linear, &inverted)));
        assert_ne!(compare_ramp(&near_linear, &inverted), RampVerdict::Match);
    }

    #[test]
    fn eight_bit_rounding_gets_one_full_write() {
        let mut ramp = [[0u16; RAMP_LEN]; 3];
        ramp[0][1] = 100;
        let verdict = compare_ramp(&ramp, &ramp);
        assert!(!ramp_needs_write(&verdict));
        assert!(ramp_held(&verdict));
        let mut actual = ramp;
        actual[0][1] = round_to_byte_ramp(100);
        let quantized = compare_ramp(&ramp, &actual);
        assert!(matches!(quantized, RampVerdict::MatchQuantized { .. }));
        assert!(ramp_needs_write(&quantized));
        assert!(!ramp_needs_write_kept(&quantized, true));
        assert!(ramp_held(&quantized));
        actual[0][1] = 400;
        let mismatch = compare_ramp(&ramp, &actual);
        assert!(ramp_needs_write(&mismatch));
        assert!(ramp_needs_write_kept(&mismatch, true));
        assert!(!ramp_held(&mismatch));
    }

    #[test]
    fn eight_bit_rounding_is_the_same_curve() {
        let mut samples = vec![vec![0u16; RAMP_LEN]; 3];
        for (index, sample) in samples[0].iter_mut().enumerate() {
            *sample = (index as u16).saturating_mul(200);
        }
        let curve = samples[0].clone();
        samples[1].clone_from(&curve);
        samples[2].clone_from(&curve);
        let expected = expected_ramp(&table(3, 2, samples)).expect("ramp");
        let mut actual = [[0u16; RAMP_LEN]; 3];
        for channel in 0..3 {
            for index in 0..RAMP_LEN {
                actual[channel][index] = round_to_byte_ramp(expected[channel][index]);
            }
        }
        match compare_ramp(&expected, &actual) {
            RampVerdict::MatchQuantized { max_abs } => assert!(max_abs > 0 && max_abs <= 128),
            other => panic!("expected quantized match, got {other:?}"),
        }
    }

    #[test]
    fn reads_the_monitor_name_descriptor() {
        let mut edid = vec![0u8; 128];
        edid[54..58].copy_from_slice(&[0, 0, 0, 0xFC]);
        edid[59..66].copy_from_slice(b"32UQ85R");
        edid[66] = 0x0A;
        assert_eq!(monitor_name_from_edid(&edid).as_deref(), Some("32UQ85R"));
    }

    #[test]
    fn other_vcgt_shapes_are_not_compared() {
        assert!(
            expected_ramp(&Vcgt::Missing)
                .unwrap_err()
                .contains("no vcgt")
        );
        assert!(
            expected_ramp(&Vcgt::Formula { channels: 3 })
                .unwrap_err()
                .contains("formula")
        );
        let short = Vcgt::Table {
            channels: 3,
            entry_count: 2,
            entry_size: 2,
            samples: vec![vec![0, 1]; 3],
        };
        assert!(expected_ramp(&short).unwrap_err().contains("256"));
    }

    #[test]
    fn lists_attached_displays_and_reads_their_ramps() {
        let status = inspect_displays(|_| Ok(None)).expect("displeje");
        assert!(
            !status.is_empty(),
            "EnumDisplayMonitors nenašel žádný skutečný displej"
        );
        let mut readable = 0;
        for display in &status {
            assert!(
                display.listed.gdi_device.starts_with(r"\\.\DISPLAY"),
                "{}",
                display.listed.gdi_device
            );
            assert!(
                !display.listed.device_key.is_empty(),
                "chybí device key u {}",
                display.listed.gdi_device
            );
            match &display.ramp {
                RampVerdict::Skipped(reason) => {
                    assert!(reason.contains("profile"));
                    readable += 1;
                }
                RampVerdict::Unreadable(error) => panic!("{error}"),
                other => panic!("bez vcgt se rampa nesrovnává, přišlo {other:?}"),
            }
        }
        assert!(readable > 0);
        let (work_w, work_h) = primary_work_area().expect("pracovní plocha");
        assert!(work_w > 0 && work_h > 0);
    }

    #[test]
    fn compares_the_stored_profile_without_writing() {
        let path = std::path::Path::new(crate::icc::DEFAULT_PROFILE);
        if !path.is_file() {
            return;
        }
        let info = crate::icc::load_profile(path).expect("profil");
        let status = inspect_displays(|_| Ok(Some(info.vcgt.clone()))).expect("displeje");
        assert!(!status.is_empty());
        for display in &status {
            assert!(
                matches!(
                    display.ramp,
                    RampVerdict::Match
                        | RampVerdict::MatchQuantized { .. }
                        | RampVerdict::Mismatch { .. }
                ),
                "{}: {}",
                display.listed.gdi_device,
                display.ramp.summary_in(crate::locale::Lang::En)
            );
        }
    }
}
