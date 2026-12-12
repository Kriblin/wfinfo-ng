//! Image preparation and OCR for the inventory screen.

use image::{DynamicImage, GenericImageView, GrayImage, Luma, Pixel, Rgb, imageops::FilterType};
use palette::{FromColor, Hsl, Srgb};

use crate::{
    error::Result,
    ocr::{Word, image_to_words, line_to_words, with_ocr},
    snapit::layout::{Rect, parse_count},
    theme::Theme,
};

/// Factor the screenshot is scaled by before OCR. Inventory labels are small, and Tesseract
/// reads text best at a cap height of roughly 30 px.
pub const UPSCALE: u32 = 2;

/// Maximum difference per channel from the theme's text color.
const LABEL_TEXT_TOLERANCE: i16 = 22;

/// Area with the screen title and tabs ("INVENTORY", "MISCELLANEOUS") at 1080p. It is drawn
/// in the theme's text color on a dark background, without item art.
const HEADER_LEFT: f32 = 60.0;
const HEADER_RIGHT: f32 = 700.0;
const HEADER_TOP: f32 = 40.0;
const HEADER_BOTTOM: f32 = 140.0;
/// Pixels darker than this are background and say nothing about the theme.
const MIN_TEXT_LIGHTNESS: f32 = 0.3;

/// Color the theme draws the item names in: its primary color.
pub fn text_color(theme: &Theme) -> Rgb<u8> {
    let rgb = Srgb::from_color(theme.primary());
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    Rgb([channel(rgb.red), channel(rgb.green), channel(rgb.blue)])
}

/// Detects the UI theme from the header of the inventory screen, the way the reward screen
/// detection does: every text pixel votes for the theme with the closest primary color.
pub fn detect_inventory_theme(image: &DynamicImage) -> Option<Theme> {
    let scale = image.height() as f32 / 1080.0;
    let x_range = (HEADER_LEFT * scale) as u32..((HEADER_RIGHT * scale) as u32).min(image.width());
    let y_range = (HEADER_TOP * scale) as u32..((HEADER_BOTTOM * scale) as u32).min(image.height());

    let mut weights: Vec<(Theme, f32)> = Vec::new();
    for y in y_range {
        for x in x_range.clone() {
            let pixel = image.get_pixel(x, y).to_rgb();
            let rgb = Srgb::new(pixel[0], pixel[1], pixel[2]).into_format::<f32>();
            if Hsl::from_color(rgb).lightness < MIN_TEXT_LIGHTNESS {
                continue;
            }
            let (theme, distance) = Theme::closest_from_color(pixel);
            let weight = 1.0 / (1.0 + distance).powi(4);
            match weights.iter_mut().find(|(known, _)| *known == theme) {
                Some((_, total)) => *total += weight,
                None => weights.push((theme, weight)),
            }
        }
    }
    weights
        .into_iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(theme, _)| theme)
}

/// Whether a pixel has the color of the item names.
///
/// The item art behind the names has a much wider range of colors, so a narrow band around
/// the name color separates the text best.
pub fn is_text_pixel(rgb: Rgb<u8>, text_color: Rgb<u8>) -> bool {
    rgb.0.iter().zip(text_color.0).all(|(&channel, target)| {
        (i16::from(channel) - i16::from(target)).abs() <= LABEL_TEXT_TOLERANCE
    })
}

/// Black where the screenshot has the theme's text color, white elsewhere.
fn text_mask(image: &DynamicImage, theme: &Theme) -> GrayImage {
    let color = text_color(theme);
    let rgb = image.to_rgb8();
    let mut mask = GrayImage::new(rgb.width(), rgb.height());
    for (x, y, pixel) in rgb.enumerate_pixels() {
        let value = if is_text_pixel(pixel.to_rgb(), color) {
            0
        } else {
            255
        };
        mask.put_pixel(x, y, Luma([value]));
    }
    mask
}

fn upscale(filtered: GrayImage) -> GrayImage {
    if UPSCALE > 1 {
        image::imageops::resize(
            &filtered,
            filtered.width() * UPSCALE,
            filtered.height() * UPSCALE,
            FilterType::Triangle,
        )
    } else {
        filtered
    }
}

/// Turns the screenshot into black text on white, scaled by [`UPSCALE`].
pub fn snapit_filter(image: &DynamicImage, theme: &Theme) -> GrayImage {
    upscale(text_mask(image, theme))
}

/// Whitens every black shape that touches the border of the mask. In a crop around a count,
/// those are the check mark next to it or lines of the item background, never the digits.
fn clear_border_shapes(mask: &mut GrayImage) {
    let (width, height) = mask.dimensions();
    let mut stack: Vec<(u32, u32)> = (0..width)
        .flat_map(|x| [(x, 0), (x, height - 1)])
        .chain((0..height).flat_map(|y| [(0, y), (width - 1, y)]))
        .collect();
    while let Some((x, y)) = stack.pop() {
        if mask.get_pixel(x, y).0[0] != 0 {
            continue;
        }
        mask.put_pixel(x, y, Luma([255]));
        for (dx, dy) in [
            (-1i64, -1i64),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ] {
            let (nx, ny) = (i64::from(x) + dx, i64::from(y) + dy);
            if (0..i64::from(width)).contains(&nx) && (0..i64::from(height)).contains(&ny) {
                stack.push((nx as u32, ny as u32));
            }
        }
    }
}

/// Height of the black pixels in the mask, 0 if there are none.
fn ink_height(mask: &GrayImage) -> u32 {
    let rows: Vec<u32> = mask
        .rows()
        .enumerate()
        .filter(|(_, row)| row.clone().any(|pixel| pixel.0[0] == 0))
        .map(|(y, _)| y as u32)
        .collect();
    match (rows.first(), rows.last()) {
        (Some(first), Some(last)) => last - first + 1,
        _ => 0,
    }
}

/// Reads the count shown in `area` of the screenshot, if there is one.
/// Bounding boxes (left, top, right, bottom; inclusive) of the 8-connected black shapes.
fn shapes(mask: &GrayImage) -> Vec<(u32, u32, u32, u32)> {
    let (width, height) = mask.dimensions();
    let mut seen = vec![false; (width * height) as usize];
    let mut boxes = Vec::new();
    for start_y in 0..height {
        for start_x in 0..width {
            let index = (start_y * width + start_x) as usize;
            if seen[index] || mask.get_pixel(start_x, start_y).0[0] != 0 {
                continue;
            }
            seen[index] = true;
            let mut bounds = (start_x, start_y, start_x, start_y);
            let mut stack = vec![(start_x, start_y)];
            while let Some((x, y)) = stack.pop() {
                bounds = (
                    bounds.0.min(x),
                    bounds.1.min(y),
                    bounds.2.max(x),
                    bounds.3.max(y),
                );
                for ny in y.saturating_sub(1)..=(y + 1).min(height - 1) {
                    for nx in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                        let neighbour = (ny * width + nx) as usize;
                        if !seen[neighbour] && mask.get_pixel(nx, ny).0[0] == 0 {
                            seen[neighbour] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            boxes.push(bounds);
        }
    }
    boxes
}

/// Keeps only the ink right of the first icon in a tile corner, which is where the count is.
/// Returns false if there is no icon: tiles without a count show none.
///
/// Icons (the check mark) are wider than a digit; digits of one number are separate shapes.
fn keep_right_of_icon(mask: &mut GrayImage, min_icon_width: u32) -> bool {
    let mut found = shapes(mask);
    found.sort_by_key(|shape| shape.0);
    let Some(&(_, _, icon_right, _)) = found
        .iter()
        .find(|(left, _, right, _)| right - left + 1 >= min_icon_width)
    else {
        return false;
    };
    for y in 0..mask.height() {
        for x in 0..=icon_right.min(mask.width() - 1) {
            mask.put_pixel(x, y, Luma([255]));
        }
    }
    true
}

/// Width of the check mark at 1080p is about 22 px, a digit is at most about 13 px wide.
const MIN_ICON_WIDTH: f32 = 17.0;
/// Digits are about 16 px high at 1080p; smaller ink is a speck of art.
const MIN_DIGIT_HEIGHT: f32 = 11.0;

/// Reads the count in the top-left corner of a tile (`corner`, see
/// [`crate::snapit::layout::count_corner`]), if there is one.
pub fn read_count(image: &DynamicImage, theme: &Theme, corner: Rect) -> Result<Option<u32>> {
    let scale = image.height() as f32 / 1080.0;
    let area = corner;
    let left = area.left.clamp(0, image.width() as i32) as u32;
    let top = area.top.clamp(0, image.height() as i32) as u32;
    let right = area.right.clamp(0, image.width() as i32) as u32;
    let bottom = area.bottom.clamp(0, image.height() as i32) as u32;
    if right <= left || bottom <= top {
        return Ok(None);
    }
    let crop = image.crop_imm(left, top, right - left, bottom - top);
    let mut mask = text_mask(&crop, theme);
    // Lines of the item background run through the corner and touch its border.
    clear_border_shapes(&mut mask);
    if !keep_right_of_icon(&mut mask, (MIN_ICON_WIDTH * scale) as u32) {
        return Ok(None);
    }
    // Without digit-sized ink Tesseract would only guess.
    if (ink_height(&mask) as f32) < MIN_DIGIT_HEIGHT * scale {
        return Ok(None);
    }
    let filtered = upscale(mask);
    // A white border helps Tesseract with text that touches the edge.
    let border = 10;
    let mut padded = GrayImage::from_pixel(
        filtered.width() + 2 * border,
        filtered.height() + 2 * border,
        Luma([255]),
    );
    image::imageops::replace(&mut padded, &filtered, i64::from(border), i64::from(border));
    let words = with_ocr(|ocr| line_to_words(ocr, &padded))?;
    let text: String = words.iter().map(|word| word.text.as_str()).collect();
    Ok(parse_count(&text))
}

/// Reads all words of the screenshot. Positions are in screenshot pixels.
pub fn read_words(image: &DynamicImage, theme: &Theme) -> Result<Vec<Word>> {
    let filtered = snapit_filter(image, theme);
    let words = with_ocr(|ocr| image_to_words(ocr, &filtered))?;
    let scale = UPSCALE as i32;
    Ok(words
        .into_iter()
        .map(|word| Word {
            left: word.left / scale,
            top: word.top / scale,
            width: word.width / scale,
            height: word.height / scale,
            ..word
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use image::Rgb;

    use super::*;

    #[test]
    fn keeps_only_the_name_color() {
        let color = text_color(&Theme::Equinox);
        assert_eq!(color, Rgb([158, 159, 167]));
        assert!(is_text_pixel(Rgb([155, 155, 165]), color));
        assert!(is_text_pixel(Rgb([140, 142, 150]), color));
        // White highlights and colored art.
        assert!(!is_text_pixel(Rgb([200, 200, 200]), color));
        assert!(!is_text_pixel(Rgb([150, 140, 110]), color));
        assert!(!is_text_pixel(Rgb([20, 15, 30]), color));
    }

    #[test]
    fn detects_theme_from_the_header() {
        for theme in [Theme::Equinox, Theme::Vitruvian, Theme::Stalker] {
            let mut image = image::RgbImage::from_pixel(1920, 1080, Rgb([15, 8, 19]));
            // Title text in the theme color, and some unrelated bright art below the header.
            for y in 60..80 {
                for x in 160..450 {
                    if x % 3 != 0 {
                        image.put_pixel(x, y, text_color(&theme));
                    }
                }
            }
            for y in 300..600 {
                for x in 100..600 {
                    image.put_pixel(x, y, Rgb([250, 120, 40]));
                }
            }
            let detected = detect_inventory_theme(&DynamicImage::ImageRgb8(image));
            assert_eq!(detected, Some(theme));
        }
    }

    #[test]
    fn dark_header_has_no_theme() {
        let image = image::RgbImage::from_pixel(1920, 1080, Rgb([15, 8, 19]));
        assert_eq!(
            detect_inventory_theme(&DynamicImage::ImageRgb8(image)),
            None
        );
    }

    #[test]
    fn filter_upscales_and_binarizes() {
        let mut image = image::RgbImage::from_pixel(4, 2, Rgb([20, 15, 30]));
        image.put_pixel(1, 0, text_color(&Theme::Equinox));
        let filtered = snapit_filter(&DynamicImage::ImageRgb8(image), &Theme::Equinox);
        assert_eq!(filtered.dimensions(), (4 * UPSCALE, 2 * UPSCALE));
        assert_eq!(filtered.get_pixel(0, 0).0, [255]);
        assert!(filtered.get_pixel(UPSCALE + UPSCALE / 2, 0).0[0] < 128);
    }

    #[test]
    fn only_ink_right_of_the_icon_is_kept() {
        let mut mask = GrayImage::from_pixel(60, 30, Luma([255]));
        // A check-mark-sized ring, then a narrow digit.
        for y in 5..27 {
            for x in 4..26 {
                let border = y == 5 || y == 26 || x == 4 || x == 25;
                if border {
                    mask.put_pixel(x, y, Luma([0]));
                }
            }
        }
        for y in 8..24 {
            for x in 33..43 {
                mask.put_pixel(x, y, Luma([0]));
            }
        }
        assert!(keep_right_of_icon(&mut mask, 17));
        assert_eq!(mask.get_pixel(4, 10).0[0], 255);
        assert_eq!(mask.get_pixel(35, 10).0[0], 0);
        assert_eq!(ink_height(&mask), 16);
    }

    #[test]
    fn corner_without_icon_has_no_count() {
        let mut mask = GrayImage::from_pixel(60, 30, Luma([255]));
        // Only a digit-like speck of art.
        for y in 8..24 {
            for x in 33..43 {
                mask.put_pixel(x, y, Luma([0]));
            }
        }
        assert!(!keep_right_of_icon(&mut mask, 17));
    }

    #[test]
    fn border_shapes_are_removed() {
        let mut mask = GrayImage::from_pixel(20, 10, Luma([255]));
        // A line through the whole area, and a digit-like block in the middle.
        for y in 0..10 {
            mask.put_pixel(2, y, Luma([0]));
        }
        for y in 2..8 {
            for x in 9..12 {
                mask.put_pixel(x, y, Luma([0]));
            }
        }
        clear_border_shapes(&mut mask);
        assert!((0..10).all(|y| mask.get_pixel(2, y).0[0] == 255));
        assert_eq!(mask.get_pixel(10, 5).0[0], 0);
        assert_eq!(ink_height(&mask), 6);
    }
}
