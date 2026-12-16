use crate::theme::Theme;
use image::{DynamicImage, GenericImageView, Pixel, Rgb};
use std::f32::consts::PI;

// Constants for UI elements at 1920x1080
const BASE_WIDTH: f32 = 1920.0;
const BASE_HEIGHT: f32 = 1080.0;
const PIXEL_REWARD_WIDTH: f32 = 968.0;
const PIXEL_REWARD_HEIGHT: f32 = 235.0;
const PIXEL_REWARD_YDISPLAY: f32 = 316.0;
const PIXEL_REWARD_LINE_HEIGHT: f32 = 48.0;

// Text segment markers (multipliers for line height/scaling)
const TEXT_SEGMENTS: [f32; 4] = [2.0, 4.0, 16.0, 21.0];

// Expected row fill ratios for scaling detection
const RATIO_TOP: f32 = 0.06;
const RATIO_MID_LOW: f32 = 0.24;
const RATIO_MID_HIGH: f32 = 0.26;
const RATIO_BOT: f32 = 0.007;

/// The area around the reward names and the in-game UI scale the names were found at.
struct RewardBand {
    /// The area around the reward names, cut from the screenshot at `top`.
    prefilter: DynamicImage,
    top: u32,
    /// The screenshot's size relative to 1920x1080.
    screen_scaling: f32,
    /// The in-game UI scale, from 0.5 to 0.99.
    ui_scaling: f32,
}

/// Finds the band of reward names in the screenshot and the UI scale they are drawn at.
fn find_reward_band(image: &DynamicImage, theme: &Theme) -> RewardBand {
    let screen_scaling = get_screen_scaling(image.width(), image.height());
    let (most_top, most_bot, most_left, most_width) =
        calculate_prefilter_bounds(image.width(), image.height(), screen_scaling);
    let prefilter = image.crop_imm(most_left, most_top, most_width, most_bot - most_top);
    let rows = calculate_row_histogram(&prefilter, theme);
    let ui_scaling =
        find_best_scaling(prefilter.height(), prefilter.width(), &rows, screen_scaling);
    RewardBand {
        prefilter,
        top: most_top,
        screen_scaling,
        ui_scaling,
    }
}

/// The in-game UI scale the reward names of the screenshot are drawn at, from 0.5 to 0.99.
pub fn reward_ui_scaling(image: &DynamicImage, theme: &Theme) -> f32 {
    find_reward_band(image, theme).ui_scaling
}

/// Gap between the bottom of the reward names and an overlay card below them, at 1920x1080. It
/// clears the divider under the names and the players who picked each reward, up to four rows.
const PIXEL_OVERLAY_GAP: f32 = 170.0;

/// Where an overlay card goes for each of the `slot_count` cards (3 or 4) of a reward screen
/// capture of `width` by `height` pixels, at in-game UI scale `ui_scaling`: the top centre just
/// below the card's name, in the capture's pixels, from the left.
///
/// The cards are laid out as [`CardColumns`] says. The names end
/// `PIXEL_REWARD_YDISPLAY - PIXEL_REWARD_HEIGHT` above the middle of the screen.
pub fn reward_card_anchors(
    width: u32,
    height: u32,
    slot_count: usize,
    ui_scaling: f32,
) -> Vec<(f32, f32)> {
    let columns = CardColumns::new(width, height, slot_count, ui_scaling);
    let top = height as f32 / 2.0
        - (PIXEL_REWARD_YDISPLAY - PIXEL_REWARD_HEIGHT - PIXEL_OVERLAY_GAP) * columns.scaling;
    (0..slot_count)
        .map(|slot| (columns.left + (slot as f32 + 0.5) * columns.card_width, top))
        .collect()
}

/// Where the cards of a reward screen are across it, in the pixels of the capture.
///
/// Like WFinfo: the cards fill a band of [`PIXEL_REWARD_WIDTH`] centred horizontally, each a
/// quarter of it; fewer than four cards are centred (three start half a card in), as
/// [`extract_parts`] cuts them.
struct CardColumns {
    /// The capture's size relative to 1920x1080 times the in-game UI scale.
    scaling: f32,
    /// The left edge of the first card.
    left: f32,
    card_width: f32,
}

impl CardColumns {
    /// The columns of `slot_count` cards on a capture of `width` by `height` pixels, at in-game
    /// UI scale `ui_scaling`.
    fn new(width: u32, height: u32, slot_count: usize, ui_scaling: f32) -> Self {
        let scaling = get_screen_scaling(width, height) * ui_scaling;
        let card_width = PIXEL_REWARD_WIDTH * scaling / 4.0;
        Self {
            scaling,
            left: width as f32 / 2.0 - card_width * slot_count as f32 / 2.0,
            card_width,
        }
    }
}

/// Extracts reward box images from the screenshot.
pub fn extract_parts(image: &DynamicImage, theme: &Theme) -> Vec<DynamicImage> {
    let height = image.height() as f32;
    let RewardBand {
        prefilter,
        top: most_top,
        screen_scaling,
        ui_scaling: scaling,
    } = find_reward_band(image, theme);

    let high_scaling = if scaling < 1.0 {
        scaling + 0.01
    } else {
        scaling
    };
    let low_scaling = if scaling > 0.5 {
        scaling + 0.01
    } else {
        scaling
    };

    let crop_width = PIXEL_REWARD_WIDTH * screen_scaling * high_scaling;
    let crop_left = prefilter.width() as f32 / 2.0 - crop_width / 2.0;

    let crop_top_abs = height / 2.0
        - (PIXEL_REWARD_YDISPLAY - PIXEL_REWARD_HEIGHT + PIXEL_REWARD_LINE_HEIGHT)
            * screen_scaling
            * high_scaling;

    let crop_bot_abs =
        height / 2.0 - (PIXEL_REWARD_YDISPLAY - PIXEL_REWARD_HEIGHT) * screen_scaling * low_scaling;

    let crop_top = crop_top_abs - most_top as f32;
    let crop_height = crop_bot_abs - crop_top_abs;

    let partial_screenshot = DynamicImage::ImageRgb8(prefilter.into_rgb8()).crop_imm(
        crop_left as u32,
        crop_top as u32,
        crop_width as u32,
        crop_height as u32,
    );

    filter_and_separate_parts_from_part_box(partial_screenshot, theme)
}

/// Filters the reward box image and separates it into individual item images.
pub fn filter_and_separate_parts_from_part_box(
    image: DynamicImage,
    theme: &Theme,
) -> Vec<DynamicImage> {
    let mut filtered = image.into_rgb8();
    let mut total_even = 0.0;
    let mut total_odd = 0.0;

    let width = filtered.width();
    let height = filtered.height();

    for x in 0..width {
        let mut count = 0;
        for y in 0..height {
            let pixel = filtered.get_pixel_mut(x, y);
            if theme.threshold_filter(*pixel) {
                *pixel = Rgb([0, 0, 0]);
                count += 1;
            } else {
                *pixel = Rgb([255, 255, 255]);
            }
        }

        let count = count.min(height / 3);
        let cosine = (8.0 * x as f32 * PI / width as f32).cos();
        let weight = cosine.powi(3) * count as f32;

        if cosine < 0.0 {
            total_even -= weight;
        } else if cosine > 0.0 {
            total_odd += weight;
        }
    }

    if total_even == 0.0 && total_odd == 0.0 {
        return vec![];
    }

    let box_width = width / 4;
    let (curr_left, player_count) = if total_odd > total_even {
        (box_width / 2, 3)
    } else {
        (0, 4)
    };

    let dynamic_image = DynamicImage::ImageRgb8(filtered);
    (0..player_count)
        .map(|i| dynamic_image.crop_imm(curr_left + i * box_width, 0, box_width, height))
        .collect()
}

/// The reward card at `(x, y)` of a reward screen capture of `width` by `height` pixels, as an
/// index from the left, when the screen shows `slot_count` cards (3 or 4) at in-game UI scale
/// `ui_scaling`.
///
/// Like WFinfo's `GetSelectedReward`: the cards are laid out as [`CardColumns`] says, from
/// [`PIXEL_REWARD_YDISPLAY`] above the middle of the screen down to the reward names.
pub fn reward_slot_at(
    width: u32,
    height: u32,
    slot_count: usize,
    ui_scaling: f32,
    (x, y): (f32, f32),
) -> Option<usize> {
    if !(1..=4).contains(&slot_count) {
        return None;
    }
    let CardColumns {
        scaling,
        left,
        card_width,
    } = CardColumns::new(width, height, slot_count, ui_scaling);
    let middle = height as f32 / 2.0;
    let top = middle - PIXEL_REWARD_YDISPLAY * scaling;
    let bottom = middle - (PIXEL_REWARD_YDISPLAY - PIXEL_REWARD_HEIGHT) * scaling * 0.5;
    if y < top || y > bottom {
        return None;
    }

    let offset = x - left;
    if offset < 0.0 {
        return None;
    }
    let slot = (offset / card_width) as usize;
    (slot < slot_count).then_some(slot)
}

fn get_screen_scaling(width: u32, height: u32) -> f32 {
    if width as f32 * BASE_HEIGHT > height as f32 * BASE_WIDTH {
        height as f32 / BASE_HEIGHT
    } else {
        width as f32 / BASE_WIDTH
    }
}

fn calculate_prefilter_bounds(
    width: u32,
    height: u32,
    screen_scaling: f32,
) -> (u32, u32, u32, u32) {
    let width_f = width as f32;
    let height_f = height as f32;
    let most_width = PIXEL_REWARD_WIDTH * screen_scaling;
    let most_left = width_f / 2.0 - most_width / 2.0;

    let most_top = height_f / 2.0
        - ((PIXEL_REWARD_YDISPLAY - PIXEL_REWARD_HEIGHT + PIXEL_REWARD_LINE_HEIGHT)
            * screen_scaling);
    let most_bot =
        height_f / 2.0 - ((PIXEL_REWARD_YDISPLAY - PIXEL_REWARD_HEIGHT) * screen_scaling * 0.5);

    (
        most_top as u32,
        most_bot as u32,
        most_left as u32,
        most_width as u32,
    )
}

fn calculate_row_histogram(image: &DynamicImage, theme: &Theme) -> Vec<usize> {
    (0..image.height())
        .map(|y| {
            (0..image.width())
                .filter(|&x| theme.threshold_filter(image.get_pixel(x, y).to_rgb()))
                .count()
        })
        .collect()
}

fn find_best_scaling(
    image_height: u32,
    image_width: u32,
    rows: &[usize],
    screen_scaling: f32,
) -> f32 {
    let line_height = (PIXEL_REWARD_LINE_HEIGHT / 2.0 * screen_scaling) as usize;
    let top_line_100 = image_height as usize - line_height;
    let top_line_50 = line_height / 2;

    let mut best_scale = 50;
    let mut lowest_weight = f32::MAX;

    for i in 0..50 {
        let scale = 50 + i;
        let scale_f = scale as f32 / 100.0;
        let scale_width = image_width as f32 * scale_f;

        let y_from_top = image_height as usize
            - (i as f32 * (top_line_100 - top_line_50) as f32 / 50.0 + top_line_50 as f32) as usize;

        let text_top = (screen_scaling * TEXT_SEGMENTS[0] * scale_f) as usize;
        let text_top_bot = (screen_scaling * TEXT_SEGMENTS[1] * scale_f) as usize;
        let text_both_bot = (screen_scaling * TEXT_SEGMENTS[2] * scale_f) as usize;
        let text_tail_bot = (screen_scaling * TEXT_SEGMENTS[3] * scale_f) as usize;

        let mut w_top = 0.0;
        for loc in text_top..=text_top_bot {
            w_top += (scale_width * RATIO_TOP - rows[y_from_top + loc] as f32).abs();
        }
        w_top /= (text_top_bot - text_top + 1) as f32;

        let mut w_mid = 0.0;
        for loc in text_top_bot + 1..text_both_bot {
            let row_fill = rows[y_from_top + loc] as f32;
            if row_fill < scale_width / 15.0 {
                w_mid += (scale_width * RATIO_MID_HIGH - row_fill) * 5.0;
            } else {
                w_mid += (scale_width * RATIO_MID_LOW - row_fill).abs();
            }
        }
        w_mid /= (text_both_bot - text_top_bot - 2).max(1) as f32;

        let mut w_bot = 0.0;
        for loc in text_both_bot..text_tail_bot {
            w_bot += 10.0 * (scale_width * RATIO_BOT - rows[y_from_top + loc] as f32).abs();
        }
        w_bot /= (text_tail_bot - text_both_bot - 1).max(1) as f32;

        let total_weight = w_top + w_mid + w_bot;
        if total_weight < lowest_weight {
            lowest_weight = total_weight;
            best_scale = scale;
        }
    }

    best_scale as f32 / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_cards_at_1080p() {
        // Cards are 242 px wide from x = 476; the band spans y = 224..=499.5.
        let slot = |x, y| reward_slot_at(1920, 1080, 4, 1.0, (x, y));
        assert_eq!(slot(480.0, 300.0), Some(0));
        assert_eq!(slot(710.0, 300.0), Some(0));
        assert_eq!(slot(720.0, 480.0), Some(1));
        assert_eq!(slot(1200.0, 300.0), Some(2));
        assert_eq!(slot(1440.0, 300.0), Some(3));
        // Beside the cards, above them and below the names.
        assert_eq!(slot(470.0, 300.0), None);
        assert_eq!(slot(1450.0, 300.0), None);
        assert_eq!(slot(960.0, 200.0), None);
        assert_eq!(slot(960.0, 520.0), None);
    }

    #[test]
    fn three_cards_are_centred() {
        // Three cards of 242 px start at x = 597.
        let slot = |x| reward_slot_at(1920, 1080, 3, 1.0, (x, 300.0));
        assert_eq!(slot(590.0), None);
        assert_eq!(slot(600.0), Some(0));
        assert_eq!(slot(960.0), Some(1));
        assert_eq!(slot(1320.0), Some(2));
        assert_eq!(slot(1330.0), None);
    }

    #[test]
    fn scales_with_the_resolution() {
        // 2560x1440 is 1080p scaled by 4/3.
        assert_eq!(reward_slot_at(2560, 1440, 4, 1.0, (640.0, 400.0)), Some(0));
        assert_eq!(reward_slot_at(2560, 1440, 4, 1.0, (1300.0, 400.0)), Some(2));
        assert_eq!(reward_slot_at(2560, 1440, 4, 1.0, (620.0, 400.0)), None);
        // Ultrawide: scaled by the height, centred.
        assert_eq!(
            reward_slot_at(3440, 1440, 4, 1.0, (1720.0 - 10.0, 400.0)),
            Some(1)
        );
        assert_eq!(
            reward_slot_at(3440, 1440, 4, 1.0, (1720.0 + 10.0, 400.0)),
            Some(2)
        );
    }

    #[test]
    fn card_anchors_are_below_each_name() {
        // Four cards of 242 px from x = 476, names ending at y = 459.
        let four = reward_card_anchors(1920, 1080, 4, 1.0);
        assert_eq!(
            four,
            vec![
                (597.0, 629.0),
                (839.0, 629.0),
                (1081.0, 629.0),
                (1323.0, 629.0)
            ]
        );
        // Three cards are centred.
        let three = reward_card_anchors(1920, 1080, 3, 1.0);
        assert_eq!(three, vec![(718.0, 629.0), (960.0, 629.0), (1202.0, 629.0)]);
        // Each anchor is inside the card `reward_slot_at` finds there.
        for (slot, (x, _)) in four.iter().enumerate() {
            assert_eq!(reward_slot_at(1920, 1080, 4, 1.0, (*x, 300.0)), Some(slot));
        }
    }

    #[test]
    fn card_anchors_follow_the_ui_scale_and_resolution() {
        // At half UI scale the band is half as wide and the names end closer to the middle.
        let half = reward_card_anchors(1920, 1080, 4, 0.5);
        assert_eq!(half[0], (778.5, 584.5));
        assert_eq!(half[3], (1141.5, 584.5));
        // 4K is 1080p doubled.
        let uhd = reward_card_anchors(3840, 2160, 4, 1.0);
        assert_eq!(uhd[0], (1194.0, 1258.0));
    }

    #[test]
    fn slots_follow_the_ui_scale() {
        // At half UI scale four cards of 121 px start at x = 718 and the band spans
        // y = 382..=519.75.
        let slot = |x, y| reward_slot_at(1920, 1080, 4, 0.5, (x, y));
        assert_eq!(slot(720.0, 400.0), Some(0));
        assert_eq!(slot(845.0, 400.0), Some(1));
        assert_eq!(slot(1195.0, 400.0), Some(3));
        // Left of the first card, right of the last, and above the cards; all on cards at full scale.
        assert_eq!(slot(710.0, 400.0), None);
        assert_eq!(slot(1205.0, 400.0), None);
        assert_eq!(slot(960.0, 300.0), None);
    }

    #[test]
    fn no_slot_without_cards() {
        assert_eq!(reward_slot_at(1920, 1080, 0, 1.0, (960.0, 300.0)), None);
        assert_eq!(reward_slot_at(1920, 1080, 5, 1.0, (960.0, 300.0)), None);
    }
}
