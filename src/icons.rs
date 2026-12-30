//! Window and tray pictures. The tray fill is recoloured in memory.

use image::imageops::FilterType;
use image::{Rgba, RgbaImage};

const WINDOW_PNG: &[u8] = include_bytes!("../assets/icon.png");
const TRAY_PNG: &[u8] = include_bytes!("../assets/icon_tray.png");

const TRAY_SIZE: u32 = 64;
const FILL: [u8; 3] = [109, 130, 109];
const FILL_HEIGHT: f32 = 0.90;
const FILL_WIDTH: f32 = 0.90;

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

    fn number_rgb(self) -> [u8; 3] {
        match self {
            Self::Good | Self::Warn => [0, 0, 0],
            Self::Bad => [255, 255, 255],
        }
    }
}

pub struct Pictures {
    tray: RgbaImage,
}

impl Pictures {
    pub fn load() -> Result<Self, String> {
        let tray = decode(TRAY_PNG)?;
        Ok(Self {
            tray: image::imageops::resize(&tray, TRAY_SIZE, TRAY_SIZE, FilterType::Triangle),
        })
    }

    pub fn single_tray(&self, tone: TrayTone) -> Result<(u32, u32, Vec<u8>), String> {
        let mut image = self.tray.clone();
        recolor_fill(&mut image, tone.rgb());
        Ok(tray_rgba(image))
    }

    pub fn display_tray(
        &self,
        number: &str,
        tone: TrayTone,
    ) -> Result<(u32, u32, Vec<u8>), String> {
        let mut image = self.tray.clone();
        let fill = recolor_fill(&mut image, tone.rgb());
        if let Some(fill) = fill {
            draw_number(&mut image, fill, number, tone.number_rgb());
        }
        Ok(tray_rgba(image))
    }
}

pub fn window_rgba() -> Result<(u32, u32, Vec<u8>), String> {
    let image = decode(WINDOW_PNG)?;
    Ok((image.width(), image.height(), image.into_raw()))
}

fn decode(bytes: &[u8]) -> Result<RgbaImage, String> {
    image::load_from_memory(bytes)
        .map(|image| image.into_rgba8())
        .map_err(|error| format!("cannot read the icon: {error}"))
}

fn tray_rgba(image: RgbaImage) -> (u32, u32, Vec<u8>) {
    if image.width() == TRAY_SIZE && image.height() == TRAY_SIZE {
        (TRAY_SIZE, TRAY_SIZE, image.into_raw())
    } else {
        let scaled = image::imageops::resize(&image, TRAY_SIZE, TRAY_SIZE, FilterType::Triangle);
        (TRAY_SIZE, TRAY_SIZE, scaled.into_raw())
    }
}

#[derive(Clone, Copy)]
struct FillRect {
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
}

impl FillRect {
    fn width(self) -> f32 {
        (self.max_x - self.min_x + 1) as f32
    }

    fn height(self) -> f32 {
        (self.max_y - self.min_y + 1) as f32
    }

    fn cx(self) -> f32 {
        (self.min_x + self.max_x) as f32 / 2.0
    }

    fn cy(self) -> f32 {
        (self.min_y + self.max_y) as f32 / 2.0
    }
}

fn is_fill(pixel: &Rgba<u8>) -> bool {
    pixel[3] >= 16
        && pixel[0].abs_diff(FILL[0]) <= 8
        && pixel[1].abs_diff(FILL[1]) <= 8
        && pixel[2].abs_diff(FILL[2]) <= 8
}

fn recolor_fill(image: &mut RgbaImage, color: [u8; 3]) -> Option<FillRect> {
    let mut min_x = image.width();
    let mut min_y = image.height();
    let mut max_x = 0;
    let mut max_y = 0;
    let mut found = false;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        if !is_fill(pixel) {
            continue;
        }
        found = true;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
        pixel[0] = color[0];
        pixel[1] = color[1];
        pixel[2] = color[2];
    }
    found.then_some(FillRect {
        min_x,
        min_y,
        max_x,
        max_y,
    })
}

fn draw_number(image: &mut RgbaImage, fill: FillRect, number: &str, color: [u8; 3]) {
    let digits: Vec<char> = number.chars().filter(|ch| ch.is_ascii_digit()).collect();
    if digits.is_empty() {
        return;
    }
    let glyph_w = 5.0;
    let glyph_h = 7.0;
    let gap = 1.0;
    let count = digits.len() as f32;
    let mut scale = (fill.height() * FILL_HEIGHT / glyph_h).max(1.0);
    let mut width = (count * glyph_w + (count - 1.0) * gap) * scale;
    let max_width = fill.width() * FILL_WIDTH;
    if width > max_width {
        scale *= max_width / width;
        width = max_width;
    }
    let height = glyph_h * scale;
    let origin_x = fill.cx() - width / 2.0;
    let origin_y = fill.cy() - height / 2.0;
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
                    fill,
                    left + col as f32 * scale,
                    origin_y + row as f32 * scale,
                    scale,
                    color,
                );
            }
        }
    }
}

fn fill_block(
    image: &mut RgbaImage,
    fill: FillRect,
    left: f32,
    top: f32,
    size: f32,
    color: [u8; 3],
) {
    let x0 = left.floor().max(fill.min_x as f32).max(0.0) as u32;
    let y0 = top.floor().max(fill.min_y as f32).max(0.0) as u32;
    let x1 = (left + size)
        .ceil()
        .min((fill.max_x + 1) as f32)
        .min(image.width() as f32) as u32;
    let y1 = (top + size)
        .ceil()
        .min((fill.max_y + 1) as f32)
        .min(image.height() as f32) as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            image.put_pixel(x, y, Rgba([color[0], color[1], color[2], 255]));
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
                .any(|pixel| pixel[0] == 80 && pixel[1] == 170 && pixel[2] == 110)
        );
        assert!(
            green
                .chunks(4)
                .all(|pixel| !(pixel[0] == FILL[0] && pixel[1] == FILL[1] && pixel[2] == FILL[2]))
        );

        let (_, _, numbered) = pictures.display_tray("2", TrayTone::Bad).expect("display");
        assert!(
            numbered
                .chunks(4)
                .any(|pixel| pixel[0] > 240 && pixel[1] > 240 && pixel[2] > 240)
        );
        let (_, _, yellow) = pictures.display_tray("1", TrayTone::Warn).expect("yellow");
        assert!(
            yellow
                .chunks(4)
                .any(|pixel| pixel[0] < 20 && pixel[1] < 20 && pixel[2] < 20)
        );
        assert_eq!(display_number(r"\\.\DISPLAY2"), "2");
    }
}
