//! Window and tray pictures. Status circles are recoloured in memory.

use image::imageops::FilterType;
use image::{Rgba, RgbaImage};

const WINDOW_PNG: &[u8] = include_bytes!("../assets/icon.png");
const TRAY_SINGLE_PNG: &[u8] = include_bytes!("../assets/icon_tray-single.png");
const TRAY_DISPLAY_PNG: &[u8] = include_bytes!("../assets/icon_tray.png");

const TRAY_SIZE: u32 = 64;
const NUMBER_CIRCLE: [u8; 3] = [13, 32, 85];
const TAN: [u8; 3] = [173, 144, 125];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayTone {
    Good,
    Warn,
    Bad,
}

impl TrayTone {
    fn rgb(self) -> [u8; 3] {
        match self {
            Self::Good => [80, 170, 110],
            Self::Warn => [220, 170, 70],
            Self::Bad => [220, 80, 70],
        }
    }
}

#[derive(Clone)]
pub struct Pictures {
    window: RgbaImage,
    single: RgbaImage,
    display: RgbaImage,
}

impl Pictures {
    pub fn load() -> Result<Self, String> {
        Ok(Self {
            window: decode(WINDOW_PNG)?,
            single: decode(TRAY_SINGLE_PNG)?,
            display: decode(TRAY_DISPLAY_PNG)?,
        })
    }

    pub fn window_rgba(&self) -> (u32, u32, Vec<u8>) {
        (
            self.window.width(),
            self.window.height(),
            self.window.as_raw().clone(),
        )
    }

    pub fn single_tray(&self, tone: TrayTone) -> Result<(u32, u32, Vec<u8>), String> {
        let mut image = self.single.clone();
        recolor_black_circle(&mut image, tone.rgb());
        Ok(tray_rgba(image))
    }

    pub fn display_tray(
        &self,
        number: &str,
        tone: TrayTone,
    ) -> Result<(u32, u32, Vec<u8>), String> {
        let mut image = self.display.clone();
        let circle = recolor_tan_circle(&mut image);
        recolor_black_circle(&mut image, tone.rgb());
        if let Some(circle) = circle {
            draw_number(&mut image, circle, number);
        }
        Ok(tray_rgba(image))
    }
}

fn decode(bytes: &[u8]) -> Result<RgbaImage, String> {
    image::load_from_memory(bytes)
        .map(|image| image.into_rgba8())
        .map_err(|error| format!("cannot read the icon: {error}"))
}

fn tray_rgba(image: RgbaImage) -> (u32, u32, Vec<u8>) {
    let scaled = image::imageops::resize(&image, TRAY_SIZE, TRAY_SIZE, FilterType::Triangle);
    (TRAY_SIZE, TRAY_SIZE, scaled.into_raw())
}

fn recolor_black_circle(image: &mut RgbaImage, color: [u8; 3]) {
    let Some(circle) = find_circle(image, |x, y, pixel| {
        x > image.width() * 3 / 5 && y > image.height() / 2 && tight_black(pixel)
    }) else {
        return;
    };
    recolor_inside(image, circle, near_black, color);
}

fn tight_black(pixel: &Rgba<u8>) -> bool {
    pixel[3] >= 200 && pixel[0] <= 8 && pixel[1] <= 8 && pixel[2] <= 8
}

fn near_black(pixel: &Rgba<u8>) -> bool {
    pixel[3] >= 16 && pixel[0] <= 32 && pixel[1] <= 32 && pixel[2] <= 32
}

#[derive(Clone, Copy)]
struct Circle {
    cx: f32,
    cy: f32,
    radius: f32,
}

fn recolor_tan_circle(image: &mut RgbaImage) -> Option<Circle> {
    let circle = find_circle(image, |x, y, pixel| {
        x > image.width() * 3 / 5 && y < image.height() / 2 && near_tan(pixel)
    })?;
    recolor_inside(image, circle, near_tan, NUMBER_CIRCLE);
    Some(circle)
}

fn near_tan(pixel: &Rgba<u8>) -> bool {
    pixel[3] >= 16
        && pixel[0].abs_diff(TAN[0]) <= 12
        && pixel[1].abs_diff(TAN[1]) <= 12
        && pixel[2].abs_diff(TAN[2]) <= 12
}

fn find_circle(
    image: &RgbaImage,
    predicate: impl Fn(u32, u32, &Rgba<u8>) -> bool,
) -> Option<Circle> {
    let mut min_x = image.width();
    let mut min_y = image.height();
    let mut max_x = 0;
    let mut max_y = 0;
    let mut found = false;
    for (x, y, pixel) in image.enumerate_pixels() {
        if !predicate(x, y, pixel) {
            continue;
        }
        found = true;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    }
    if !found {
        return None;
    }
    Some(Circle {
        cx: (min_x + max_x) as f32 / 2.0,
        cy: (min_y + max_y) as f32 / 2.0,
        radius: ((max_x - min_x).max(max_y - min_y) as f32) / 2.0,
    })
}

fn recolor_inside(
    image: &mut RgbaImage,
    circle: Circle,
    predicate: impl Fn(&Rgba<u8>) -> bool,
    color: [u8; 3],
) {
    let radius = circle.radius + 2.0;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        if !predicate(pixel) {
            continue;
        }
        let dx = x as f32 - circle.cx;
        let dy = y as f32 - circle.cy;
        if dx * dx + dy * dy <= radius * radius {
            pixel[0] = color[0];
            pixel[1] = color[1];
            pixel[2] = color[2];
        }
    }
}

fn draw_number(image: &mut RgbaImage, circle: Circle, number: &str) {
    let digits: Vec<char> = number.chars().filter(|ch| ch.is_ascii_digit()).collect();
    if digits.is_empty() {
        return;
    }
    let glyph_w = 5.0;
    let glyph_h = 7.0;
    let gap = 1.0;
    let count = digits.len() as f32;
    let scale = (circle.radius * 1.15 / glyph_h).max(1.0);
    let width = (count * glyph_w + (count - 1.0) * gap) * scale;
    let height = glyph_h * scale;
    let origin_x = circle.cx - width / 2.0;
    let origin_y = circle.cy - height / 2.0;
    for (index, digit) in digits.iter().enumerate() {
        let bits = glyph(*digit);
        let left = origin_x + index as f32 * (glyph_w + gap) * scale;
        for row in 0..7 {
            for col in 0..5 {
                if bits[row] & (1 << (4 - col)) == 0 {
                    continue;
                }
                fill_block(
                    image,
                    circle,
                    left + col as f32 * scale,
                    origin_y + row as f32 * scale,
                    scale,
                );
            }
        }
    }
}

fn fill_block(image: &mut RgbaImage, circle: Circle, left: f32, top: f32, size: f32) {
    let x0 = left.floor().max(0.0) as u32;
    let y0 = top.floor().max(0.0) as u32;
    let x1 = (left + size).ceil().min(image.width() as f32) as u32;
    let y1 = (top + size).ceil().min(image.height() as f32) as u32;
    let radius = (circle.radius - 4.0).max(1.0);
    for y in y0..y1 {
        for x in x0..x1 {
            let dx = x as f32 - circle.cx;
            let dy = y as f32 - circle.cy;
            if dx * dx + dy * dy <= radius * radius {
                image.put_pixel(x, y, Rgba([255, 255, 255, 255]));
            }
        }
    }
}

fn glyph(digit: char) -> [u8; 7] {
    match digit {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b01110, 0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
        ],
        _ => [0; 7],
    }
}

pub fn display_number(gdi: &str) -> String {
    gdi.rsplit("DISPLAY")
        .next()
        .filter(|part| !part.is_empty())
        .unwrap_or("?")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_icons_recolor_and_keep_one_source_picture() {
        let pictures = Pictures::load().expect("icons");
        let (width, height, green) = pictures.single_tray(TrayTone::Good).expect("single");
        assert_eq!((width, height), (TRAY_SIZE, TRAY_SIZE));
        assert!(
            green
                .chunks(4)
                .any(|pixel| pixel[1] > pixel[0] && pixel[1] > 80)
        );

        let (_, _, numbered) = pictures.display_tray("2", TrayTone::Bad).expect("display");
        assert!(
            numbered
                .chunks(4)
                .any(|pixel| pixel[0] > 240 && pixel[1] > 240 && pixel[2] > 240)
        );
        assert_eq!(display_number(r"\\.\DISPLAY2"), "2");
    }
}
