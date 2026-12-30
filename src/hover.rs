//! Small tray hover window with display facts and a coloured calibration status.

use std::sync::Mutex;
use std::time::Instant;

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CLEARTYPE_QUALITY, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DT_CALCRECT,
    DT_NOPREFIX, DT_WORDBREAK, DeleteObject, DrawTextW, EndPaint, FW_NORMAL, FW_SEMIBOLD, FillRect,
    GetMonitorInfoW, HDC, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, FindWindowW, GetCursorPos,
    GetSystemMetrics, GetWindowRect, HWND_TOPMOST, IsWindowVisible, KillTimer, LWA_ALPHA,
    RegisterClassW, SM_CXSCREEN, SM_CYSCREEN, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow, WM_PAINT,
    WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use crate::ui::{StatusTone, TrayFact};

const CLASS_NAME: &str = "HuerigTrayHover";
const WIDTH: i32 = 420;
const PAD: i32 = 12;
const GAP: i32 = 8;
const STATUS_PAD: i32 = 6;
const EDGE: i32 = 8;
const FADE_MS: u64 = 220;
const TIMER_ID: usize = 1;
const TIMER_MS: u32 = 15;

struct HoverState {
    hwnd: isize,
    cards: Vec<TrayFact>,
    shown: bool,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    icon: (i32, i32, i32, i32),
    alpha: u8,
    fade_from: u8,
    fade_to: u8,
    fade_started: Option<Instant>,
}

static HOVER: Mutex<HoverState> = Mutex::new(HoverState {
    hwnd: 0,
    cards: Vec::new(),
    shown: false,
    x: 0,
    y: 0,
    width: 0,
    height: 0,
    icon: (0, 0, 0, 0),
    alpha: 0,
    fade_from: 0,
    fade_to: 0,
    fade_started: None,
});

fn hwnd_of(value: isize) -> HWND {
    value as HWND
}

pub fn cursor_in(place: (i32, i32, i32, i32)) -> bool {
    let mut cursor = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut cursor) } == 0 {
        return false;
    }
    let (x, y, w, h) = place;
    cursor.x >= x && cursor.x < x + w && cursor.y >= y && cursor.y < y + h
}

pub fn button_down() -> bool {
    unsafe { GetAsyncKeyState(VK_LBUTTON as i32) < 0 || GetAsyncKeyState(VK_RBUTTON as i32) < 0 }
}

pub fn hide_if_clicked() {
    let (shown, icon) = {
        let state = HOVER.lock().expect("hover");
        (state.shown, state.icon)
    };
    if shown && button_down() && cursor_in(icon) {
        hide();
    }
}

pub fn is_fading() -> bool {
    HOVER.lock().expect("hover").fade_started.is_some()
}

pub fn tick_fade() {
    let hwnd = HOVER.lock().expect("hover").hwnd;
    if hwnd != 0 {
        on_timer(hwnd_of(hwnd));
    }
}

pub fn show(cards: Vec<TrayFact>, icon_x: i32, icon_y: i32, icon_w: i32, icon_h: i32) {
    if cards.is_empty() {
        hide();
        return;
    }
    let hwnd = ensure_window();
    if hwnd == 0 {
        return;
    }
    let hwnd = hwnd_of(hwnd);
    let scale = scale_for(hwnd);
    let width = scale_px(WIDTH, scale);
    let (same_cards, cards_changed, old_height) = {
        let state = HOVER.lock().expect("hover");
        (
            state.shown && state.cards == cards && state.width == width,
            state.cards != cards,
            state.height,
        )
    };
    let height = if same_cards {
        old_height
    } else {
        {
            let mut state = HOVER.lock().expect("hover");
            state.cards = cards.clone();
        }
        measure_height(hwnd, width, scale)
    };
    {
        let mut state = HOVER.lock().expect("hover");
        state.cards = cards;
        state.icon = (icon_x, icon_y, icon_w, icon_h);
    }
    let (x, y) = place(
        icon_x,
        icon_y,
        icon_w,
        icon_h,
        width,
        height,
        scale,
        overflow_rect(),
    );
    let (already_in, fading_out, visible) = {
        let state = HOVER.lock().expect("hover");
        (
            state.shown
                && state.fade_to == 255
                && state.x == x
                && state.y == y
                && state.width == width
                && state.height == height,
            state.shown && state.fade_to == 0,
            state.shown,
        )
    };
    if already_in {
        if cards_changed {
            unsafe {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
        return;
    }
    unsafe {
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        InvalidateRect(hwnd, std::ptr::null(), 0);
        if !visible {
            set_alpha(hwnd, 0);
        }
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    {
        let mut state = HOVER.lock().expect("hover");
        state.shown = true;
        state.x = x;
        state.y = y;
        state.width = width;
        state.height = height;
        if !visible || fading_out || state.fade_to != 255 {
            start_fade(&mut state, 255);
        }
    }
    start_timer(hwnd);
}

pub fn hide() {
    let hwnd = {
        let mut state = HOVER.lock().expect("hover");
        if !state.shown {
            return;
        }
        if state.fade_to != 0 {
            start_fade(&mut state, 0);
        }
        state.hwnd
    };
    if hwnd != 0 {
        start_timer(hwnd_of(hwnd));
    }
}

fn start_fade(state: &mut HoverState, to: u8) {
    state.fade_from = state.alpha;
    state.fade_to = to;
    state.fade_started = Some(Instant::now());
}

fn faded_alpha(from: u8, to: u8, elapsed_ms: u64, duration_ms: u64) -> u8 {
    if duration_ms == 0 || elapsed_ms >= duration_ms {
        return to;
    }
    let from = i32::from(from);
    let to = i32::from(to);
    (from + (to - from) * elapsed_ms as i32 / duration_ms as i32) as u8
}

fn set_alpha(hwnd: HWND, alpha: u8) {
    unsafe {
        SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
    }
}

fn start_timer(hwnd: HWND) {
    unsafe {
        SetTimer(hwnd, TIMER_ID, TIMER_MS, None);
    }
}

fn stop_timer(hwnd: HWND) {
    unsafe {
        KillTimer(hwnd, TIMER_ID);
    }
}

fn on_timer(hwnd: HWND) {
    hide_if_clicked();
    let (alpha, done_out, fading) = {
        let mut state = HOVER.lock().expect("hover");
        if !state.shown {
            (0, true, false)
        } else if let Some(started) = state.fade_started {
            let alpha = faded_alpha(
                state.fade_from,
                state.fade_to,
                started.elapsed().as_millis() as u64,
                FADE_MS,
            );
            state.alpha = alpha;
            let done = alpha == state.fade_to;
            if done {
                state.fade_started = None;
            }
            let done_out = done && state.fade_to == 0;
            if done_out {
                state.shown = false;
                state.alpha = 0;
            }
            (state.alpha, done_out, true)
        } else {
            (state.alpha, false, false)
        }
    };
    if fading {
        set_alpha(hwnd, alpha);
    }
    if done_out {
        unsafe {
            ShowWindow(hwnd, SW_HIDE);
        }
        stop_timer(hwnd);
    }
}

fn ensure_window() -> isize {
    {
        let state = HOVER.lock().expect("hover");
        if state.hwnd != 0 {
            return state.hwnd;
        }
    }
    let class = wide(CLASS_NAME);
    let instance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let wnd = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: instance,
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    let hwnd = unsafe {
        RegisterClassW(&wnd);
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            0,
            0,
            WIDTH,
            80,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        ) as isize
    };
    if hwnd != 0 {
        set_alpha(hwnd_of(hwnd), 0);
    }
    let mut state = HOVER.lock().expect("hover");
    state.hwnd = hwnd;
    state.hwnd
}

fn scale_for(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}

fn scale_px(value: i32, scale: f32) -> i32 {
    ((value as f32) * scale).round() as i32
}

fn measure_height(hwnd: HWND, width: i32, scale: f32) -> i32 {
    let cards = HOVER.lock().expect("hover").cards.clone();
    let hdc = unsafe { windows_sys::Win32::Graphics::Gdi::GetDC(hwnd) };
    if hdc.is_null() {
        return scale_px(80, scale);
    }
    let pad = scale_px(PAD, scale);
    let gap = scale_px(GAP, scale);
    let status_pad = scale_px(STATUS_PAD, scale);
    let mut height = pad;
    for card in &cards {
        height += text_height(hdc, &card.name, true, width, scale) + scale_px(2, scale);
        height += text_height(hdc, &card.mode, false, width, scale) + scale_px(4, scale);
        height += text_height(hdc, &card.status, false, width, scale) + status_pad * 2 + gap;
    }
    unsafe {
        windows_sys::Win32::Graphics::Gdi::ReleaseDC(hwnd, hdc);
    }
    height.max(scale_px(48, scale))
}

fn place(
    icon_x: i32,
    icon_y: i32,
    icon_w: i32,
    icon_h: i32,
    width: i32,
    height: i32,
    scale: f32,
    overflow: Option<RECT>,
) -> (i32, i32) {
    let edge = scale_px(EDGE, scale);
    let work = work_area(icon_x + icon_w / 2, icon_y).unwrap_or_else(|| {
        let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
        let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };
        RECT {
            left: 0,
            top: 0,
            right: screen_w,
            bottom: screen_h,
        }
    });
    let icon = RECT {
        left: icon_x,
        top: icon_y,
        right: icon_x + icon_w,
        bottom: icon_y + icon_h,
    };
    place_at(icon, width, height, work, overflow, edge)
}

fn place_at(
    icon: RECT,
    width: i32,
    height: i32,
    work: RECT,
    overflow: Option<RECT>,
    edge: i32,
) -> (i32, i32) {
    let mut x = icon.right - width;
    let floor = hover_floor(icon, work, overflow);
    let mut y = floor - height - edge;
    if y < work.top + edge {
        y = work.top + edge;
    }
    if x < work.left + edge {
        x = work.left + edge;
    }
    if x + width > work.right - edge {
        x = (work.right - width - edge).max(work.left + edge);
    }
    if y + height > work.bottom - edge {
        y = (work.bottom - height - edge).max(work.top + edge);
    }
    (x, y)
}

fn hover_floor(icon: RECT, work: RECT, overflow: Option<RECT>) -> i32 {
    if let Some(overflow) = overflow
        && intersects(icon, overflow)
    {
        return overflow.top;
    }
    if icon.bottom <= work.bottom {
        return icon.top;
    }
    work.bottom
}

fn intersects(a: RECT, b: RECT) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}

fn overflow_rect() -> Option<RECT> {
    for class in [
        "TopLevelWindowForOverflowXamlIsland",
        "NotifyIconOverflowWindow",
    ] {
        let name = wide(class);
        let hwnd = unsafe { FindWindowW(name.as_ptr(), std::ptr::null()) };
        if hwnd.is_null() || unsafe { IsWindowVisible(hwnd) } == 0 {
            continue;
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) } != 0
            && rect.right > rect.left
            && rect.bottom > rect.top
        {
            return Some(rect);
        }
    }
    None
}

fn work_area(x: i32, y: i32) -> Option<RECT> {
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_null() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let ok = unsafe { GetMonitorInfoW(monitor, &mut info) };
    (ok != 0).then_some(info.rcWork)
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_PAINT {
        paint(hwnd);
        return 0;
    }
    if msg == WM_TIMER && wparam == TIMER_ID {
        on_timer(hwnd);
        return 0;
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn paint(hwnd: HWND) {
    let cards = HOVER.lock().expect("hover").cards.clone();
    let scale = scale_for(hwnd);
    unsafe {
        let mut paint = PAINTSTRUCT::default();
        let hdc = BeginPaint(hwnd, &mut paint);
        let mut client = RECT {
            left: 0,
            top: 0,
            right: scale_px(WIDTH, scale),
            bottom: 4000,
        };
        let _ = windows_sys::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client);
        fill(hdc, &client, rgb(0x32, 0x32, 0x32));
        SetBkMode(hdc, TRANSPARENT as i32);
        let pad = scale_px(PAD, scale);
        let mut y = pad;
        for card in &cards {
            y = draw_line(
                hdc,
                &card.name,
                y,
                true,
                rgb(0xf0, 0xf0, 0xf0),
                client.right,
                scale,
            );
            y += scale_px(2, scale);
            y = draw_line(
                hdc,
                &card.mode,
                y,
                false,
                rgb(160, 160, 160),
                client.right,
                scale,
            );
            y += scale_px(4, scale);
            y = draw_status(hdc, &card.status, y, card.tone, client.right, scale);
            y += scale_px(GAP, scale);
        }
        EndPaint(hwnd, &paint);
    }
}

fn draw_status(hdc: HDC, text: &str, top: i32, tone: StatusTone, width: i32, scale: f32) -> i32 {
    let pad = scale_px(PAD, scale);
    let status_pad = scale_px(STATUS_PAD, scale);
    let height = text_height(hdc, text, false, width, scale) + status_pad * 2;
    let rect = RECT {
        left: pad,
        top,
        right: width - pad,
        bottom: top + height,
    };
    let fill_rgb = tone.fill_rgb();
    let text_rgb = tone.text_rgb();
    fill(hdc, &rect, rgb(fill_rgb[0], fill_rgb[1], fill_rgb[2]));
    let mut text_rect = RECT {
        left: pad + status_pad,
        top: top + status_pad,
        right: width - pad - status_pad,
        bottom: top + height - status_pad,
    };
    draw_text(
        hdc,
        text,
        &mut text_rect,
        false,
        rgb(text_rgb[0], text_rgb[1], text_rgb[2]),
        scale,
    );
    top + height
}

fn draw_line(
    hdc: HDC,
    text: &str,
    top: i32,
    strong: bool,
    color: COLORREF,
    width: i32,
    scale: f32,
) -> i32 {
    let pad = scale_px(PAD, scale);
    let height = text_height(hdc, text, strong, width, scale);
    let mut rect = RECT {
        left: pad,
        top,
        right: width - pad,
        bottom: top + height,
    };
    draw_text(hdc, text, &mut rect, strong, color, scale);
    top + height
}

fn text_height(hdc: HDC, text: &str, strong: bool, width: i32, scale: f32) -> i32 {
    let pad = scale_px(PAD, scale);
    let status_pad = scale_px(STATUS_PAD, scale);
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: (width - pad * 2 - status_pad * 2).max(40),
        bottom: 0,
    };
    let wide = wide(text);
    let font = font(strong, scale);
    unsafe {
        let old = SelectObject(hdc, font as _);
        DrawTextW(
            hdc,
            wide.as_ptr(),
            -1,
            &mut rect,
            DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
        );
        SelectObject(hdc, old);
        DeleteObject(font as _);
    }
    (rect.bottom - rect.top).max(scale_px(16, scale))
}

fn draw_text(hdc: HDC, text: &str, rect: &mut RECT, strong: bool, color: COLORREF, scale: f32) {
    let wide = wide(text);
    let font = font(strong, scale);
    unsafe {
        let old = SelectObject(hdc, font as _);
        SetTextColor(hdc, color);
        DrawTextW(hdc, wide.as_ptr(), -1, rect, DT_WORDBREAK | DT_NOPREFIX);
        SelectObject(hdc, old);
        DeleteObject(font as _);
    }
}

fn font(strong: bool, scale: f32) -> windows_sys::Win32::Graphics::Gdi::HFONT {
    let face = wide("Segoe UI");
    let size = if strong { 16.0 } else { 13.0 };
    unsafe {
        CreateFontW(
            -((size * scale).round() as i32),
            0,
            0,
            0,
            if strong {
                FW_SEMIBOLD as i32
            } else {
                FW_NORMAL as i32
            },
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            0,
            face.as_ptr(),
        )
    }
}

fn fill(hdc: HDC, rect: &RECT, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(hdc, rect, brush);
        DeleteObject(brush as _);
    }
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn sits_above_the_taskbar_when_the_icon_is_on_it() {
        let work = rect(0, 0, 1920, 1040);
        let icon = rect(1800, 1040, 1824, 1080);
        let (x, y) = place_at(icon, 420, 160, work, None, 8);
        assert_eq!(x, 1824 - 420);
        assert_eq!(y, 1040 - 160 - 8);
    }

    #[test]
    fn sits_above_the_overflow_when_the_icon_is_in_it() {
        let work = rect(0, 0, 1920, 1040);
        let overflow = rect(1600, 860, 1900, 1040);
        let icon = rect(1820, 980, 1844, 1004);
        let (_, y) = place_at(icon, 420, 160, work, Some(overflow), 8);
        assert_eq!(y, 860 - 160 - 8);
        assert!(y + 160 + 8 <= overflow.top);
    }

    #[test]
    fn sits_above_the_icon_when_overflow_is_unknown() {
        let work = rect(0, 0, 1920, 1040);
        let icon = rect(1820, 980, 1844, 1004);
        let (_, y) = place_at(icon, 420, 160, work, None, 8);
        assert_eq!(y, 980 - 160 - 8);
    }

    #[test]
    fn fade_reaches_the_target_alpha() {
        assert_eq!(faded_alpha(0, 255, 0, 220), 0);
        assert_eq!(faded_alpha(0, 255, 110, 220), 127);
        assert_eq!(faded_alpha(0, 255, 220, 220), 255);
        assert_eq!(faded_alpha(255, 0, 220, 220), 0);
        assert!(FADE_MS <= 500);
    }
}
