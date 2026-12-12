//! Groups OCR words into item names and finds the stack count of each item.
//!
//! On the inventory screen every item is a tile in a grid: the name sits centered at the
//! bottom (one or two lines), and the number of items is shown next to a check mark in the
//! top-left corner. Words are assigned to grid columns first, so a name stays together even
//! when a word in the middle was not read, and names of neighbouring tiles never merge.
//! Sizes are given for a 1080p screen and scaled by the screenshot height.

use crate::ocr::Word;

/// Height the layout constants refer to.
const BASE_HEIGHT: f32 = 1080.0;
/// Width of one inventory tile, and distance between tile columns, at 1080p.
const TILE_WIDTH: f32 = 188.0;
const COLUMN_PITCH: f32 = 207.6;
/// Distance from the bottom of a name to the top of its tile at 1080p.
const NAME_BOTTOM_TO_TILE_TOP: f32 = 184.0;
/// Where the count is, relative to the top-left corner of the tile, at 1080p.
const COUNT_LEFT: f32 = 35.0;
const COUNT_RIGHT: f32 = 100.0;
const COUNT_TOP: f32 = 2.0;
const COUNT_BOTTOM: f32 = 34.0;
/// Left edge of [`count_corner`], relative to the tile, at 1080p.
const COUNT_CORNER_LEFT: f32 = 3.0;
/// Height range of label words at 1080p; anything else is noise from the item art.
const MIN_WORD_HEIGHT: f32 = 9.0;
const MAX_WORD_HEIGHT: f32 = 45.0;
/// Lines shorter than this at 1080p are not used to find the grid columns.
const MIN_GRID_LINE_WIDTH: f32 = 60.0;

/// An axis-aligned rectangle in screenshot pixels.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn of_word(word: &Word) -> Self {
        Self {
            left: word.left,
            top: word.top,
            right: word.right(),
            bottom: word.bottom(),
        }
    }

    pub fn union(self, other: Rect) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn center_x(&self) -> i32 {
        (self.left + self.right) / 2
    }

    pub fn center_y(&self) -> i32 {
        (self.top + self.bottom) / 2
    }

    fn contains_center_of(&self, other: Rect) -> bool {
        (self.left..=self.right).contains(&other.center_x())
            && (self.top..=self.bottom).contains(&other.center_y())
    }
}

/// Words that belong together: one item name on its tile.
#[derive(Clone, Debug, PartialEq)]
pub struct TextGroup {
    pub text: String,
    pub rect: Rect,
    /// Horizontal center of the tile column the name is in.
    pub column_center: i32,
}

/// A line of text: words with the same bottom edge.
#[derive(Clone, Debug)]
struct Line {
    words: Vec<String>,
    rect: Rect,
}

fn scale_for(image_height: u32) -> f32 {
    image_height as f32 / BASE_HEIGHT
}

fn is_label_word(word: &Word, scale: f32) -> bool {
    let height = word.height as f32 / scale;
    (MIN_WORD_HEIGHT..=MAX_WORD_HEIGHT).contains(&height)
        && word.text.chars().any(|c| c.is_alphanumeric() || c == '&')
}

/// Parses a stack count such as "2", "@2" (check mark read as a symbol) or "x12".
pub fn parse_count(text: &str) -> Option<u32> {
    // Ranks such as "[30]" are not counts.
    if text.contains(['[', ']']) {
        return None;
    }
    let trimmed = text.trim_start_matches(|c: char| !c.is_alphanumeric());
    let trimmed = trimmed
        .strip_prefix(['x', 'X'])
        .unwrap_or(trimmed)
        .trim_end_matches(|c: char| !c.is_alphanumeric());
    if trimmed.is_empty() || !trimmed.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    trimmed.parse().ok().filter(|&count| count > 0)
}

/// Joins words into lines: same bottom edge, and horizontal gaps of at most `max_gap`
/// word heights.
fn group_lines(words: &[&Word], max_gap: f32) -> Vec<Line> {
    let mut sorted: Vec<&Word> = words.to_vec();
    sorted.sort_by_key(|word| (word.left, word.bottom()));

    let mut lines: Vec<Line> = Vec::new();
    for word in sorted {
        let rect = Rect::of_word(word);
        let height = rect.height().max(1);
        let joined = lines.iter_mut().find(|line| {
            let line_height = line.rect.height().max(1);
            // Words over item art often take some art above them into their box, so rows are
            // compared by the bottom edge, which stays on the text.
            let same_row = (line.rect.bottom - rect.bottom).abs() <= height.min(line_height) / 2;
            let gap = rect.left - line.rect.right;
            same_row && gap as f32 <= height.max(line_height) as f32 * max_gap
        });
        match joined {
            Some(line) => {
                line.words.push(word.text.clone());
                line.rect = line.rect.union(rect);
            }
            None => lines.push(Line {
                words: vec![word.text.clone()],
                rect,
            }),
        }
    }
    lines
}

/// Joins lines into names: a line directly below another one.
fn group_names(mut lines: Vec<Line>, column_center: i32) -> Vec<TextGroup> {
    lines.sort_by_key(|line| (line.rect.top, line.rect.left));

    let mut groups: Vec<(Vec<String>, Rect)> = Vec::new();
    for line in lines {
        let line_height = line.rect.height().max(1);
        let joined = groups.iter_mut().find(|(_, rect)| {
            let vertical_gap = line.rect.top - rect.bottom;
            (-line_height / 2..=line_height).contains(&vertical_gap)
        });
        let text = line.words.join(" ");
        match joined {
            Some((texts, rect)) => {
                texts.push(text);
                *rect = rect.union(line.rect);
            }
            None => groups.push((vec![text], line.rect)),
        }
    }

    groups
        .into_iter()
        .map(|(texts, rect)| TextGroup {
            text: texts.join(" "),
            rect,
            column_center,
        })
        .collect()
}

/// Finds the horizontal offset of the tile grid: names are centered on their tiles, so the
/// centers of well-read lines repeat with the column pitch.
fn column_phase(lines: &[Line], pitch: f32, scale: f32) -> Option<f32> {
    let (mut sin, mut cos) = (0.0f32, 0.0f32);
    for line in lines {
        let width = line.rect.width() as f32;
        if width < MIN_GRID_LINE_WIDTH * scale {
            continue;
        }
        let angle = line.rect.center_x() as f32 / pitch * std::f32::consts::TAU;
        sin += angle.sin() * width;
        cos += angle.cos() * width;
    }
    if sin == 0.0 && cos == 0.0 {
        return None;
    }
    Some(sin.atan2(cos).rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU * pitch)
}

/// Groups the OCR words of an inventory screenshot into item names.
pub fn find_names(words: &[Word], image_height: u32) -> Vec<TextGroup> {
    let scale = scale_for(image_height);
    let pitch = COLUMN_PITCH * scale;
    let label_words: Vec<&Word> = words
        .iter()
        .filter(|word| is_label_word(word, scale))
        .collect();

    let Some(phase) = column_phase(&group_lines(&label_words, 1.5), pitch, scale) else {
        return Vec::new();
    };
    let column_of = |word: &Word| ((word.left + word.width / 2) as f32 - phase) / pitch;

    let mut columns: Vec<(i32, Vec<&Word>)> = Vec::new();
    for word in label_words {
        let column = column_of(word).round() as i32;
        match columns.iter_mut().find(|(known, _)| *known == column) {
            Some((_, words)) => words.push(word),
            None => columns.push((column, vec![word])),
        }
    }

    let mut names: Vec<TextGroup> = columns
        .into_iter()
        .flat_map(|(column, words)| {
            let center = (phase + column as f32 * pitch).round() as i32;
            // Within a column, words on one row belong to the same name, however far apart.
            group_names(group_lines(&words, f32::INFINITY), center)
        })
        .collect();
    names.sort_by_key(|name| (name.rect.top, name.rect.left));
    names
}

/// Area of the tile where its count is shown.
/// Top-left corner of the tile, with the check mark (or another icon) and the count right of
/// it. Starts just inside the tile so the icon is in it even when the tile position is a few
/// pixels off.
pub fn count_corner(name: &TextGroup, image_height: u32) -> Rect {
    let scale = scale_for(image_height);
    let area = count_area(name, image_height);
    let tile_left = name.column_center as f32 - TILE_WIDTH * scale / 2.0;
    Rect {
        left: (tile_left + COUNT_CORNER_LEFT * scale) as i32,
        ..area
    }
}

pub fn count_area(name: &TextGroup, image_height: u32) -> Rect {
    let scale = scale_for(image_height);
    let tile_left = name.column_center as f32 - TILE_WIDTH * scale / 2.0;
    let tile_top = name.rect.bottom as f32 - NAME_BOTTOM_TO_TILE_TOP * scale;
    Rect {
        left: (tile_left + COUNT_LEFT * scale) as i32,
        top: (tile_top + COUNT_TOP * scale) as i32,
        right: (tile_left + COUNT_RIGHT * scale) as i32,
        bottom: (tile_top + COUNT_BOTTOM * scale) as i32,
    }
}

/// Finds the stack count of the tile with `name` among the OCR words: a number in the
/// [`count_area`] of the tile.
///
/// The check mark in front of the number is often read as a symbol ("@2"), so such a word may
/// start left of the area. A plain number must start inside it: other icons in that corner are
/// sometimes read as digits.
pub fn find_count(words: &[Word], name: &TextGroup, image_height: u32) -> Option<u32> {
    let scale = scale_for(image_height);
    let area = count_area(name, image_height);
    let widened = Rect {
        left: area.left - (COUNT_LEFT * scale) as i32,
        ..area
    };
    words
        .iter()
        .filter(|word| {
            let rect = Rect::of_word(word);
            let starts_with_digit = word.text.starts_with(|c: char| c.is_ascii_digit());
            if starts_with_digit {
                area.contains_center_of(rect) && rect.left >= area.left - (2.0 * scale) as i32
            } else {
                widened.contains_center_of(rect)
            }
        })
        .find_map(|word| parse_count(&word.text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, left: i32, top: i32, width: i32, height: i32) -> Word {
        Word {
            text: text.to_string(),
            left,
            top,
            width,
            height,
            confidence: 90.0,
        }
    }

    fn texts(names: &[TextGroup]) -> Vec<&str> {
        names.iter().map(|name| name.text.as_str()).collect()
    }

    #[test]
    fn parses_counts() {
        assert_eq!(parse_count("2"), Some(2));
        assert_eq!(parse_count("@2"), Some(2));
        assert_eq!(parse_count("©230"), Some(230));
        assert_eq!(parse_count("x12"), Some(12));
        assert_eq!(parse_count("[30]"), None);
        assert_eq!(parse_count("Prime"), None);
        assert_eq!(parse_count("0"), None);
    }

    #[test]
    fn two_line_name_on_one_tile() {
        // "Galariak Prime" / "Blade Blueprint", centered at the bottom of the first tile.
        let words = [
            word("Galariak", 105, 787, 70, 20),
            word("Prime", 182, 787, 52, 20),
            word("Blade", 103, 809, 50, 20),
            word("Blueprint", 160, 809, 78, 20),
        ];
        let names = find_names(&words, 1080);
        assert_eq!(texts(&names), ["Galariak Prime Blade Blueprint"]);
        assert_eq!(
            names[0].rect,
            Rect {
                left: 103,
                top: 787,
                right: 238,
                bottom: 829
            }
        );
        assert!((names[0].column_center - 170).abs() <= 2);
    }

    #[test]
    fn neighbouring_tiles_stay_separate() {
        let words = [
            word("Sagek", 500, 787, 50, 20),
            word("Prime", 556, 787, 50, 20),
            word("Barrel", 612, 787, 58, 20),
            word("Blueprint", 548, 809, 74, 20),
            word("Sagek", 737, 787, 50, 20),
            word("Prime", 793, 787, 50, 20),
            word("Receiver", 712, 809, 72, 20),
            word("Blueprint", 790, 809, 84, 20),
            // A short word at the right edge of a tile and one at the left edge of the next.
            word("Link", 834, 365, 34, 16),
            word("Akarius", 938, 365, 62, 16),
        ];
        let names = find_names(&words, 1080);
        assert_eq!(
            texts(&names),
            [
                "Link",
                "Akarius",
                "Sagek Prime Barrel Blueprint",
                "Sagek Prime Receiver Blueprint"
            ]
        );
    }

    #[test]
    fn name_with_an_unread_word_stays_together() {
        let words = [
            // "Akbolto Prime Link" with "Prime" lost over the item art.
            word("Akbolto", 502, 587, 66, 21),
            word("Link", 634, 587, 35, 16),
            // A well-read name on the tile to the left.
            word("Akbolto", 316, 566, 66, 16),
            word("Prime", 388, 566, 52, 16),
            word("Barrel", 349, 587, 52, 16),
        ];
        let names = find_names(&words, 1080);
        assert_eq!(texts(&names), ["Akbolto Prime Barrel", "Akbolto Link"]);
    }

    #[test]
    fn ampersand_is_kept() {
        let words = [
            word("Cobra", 108, 567, 50, 16),
            word("&", 164, 567, 14, 16),
            word("Crane", 184, 567, 49, 16),
            word("Prime", 115, 588, 50, 16),
            word("Blade", 171, 588, 52, 16),
        ];
        let names = find_names(&words, 1080);
        assert_eq!(texts(&names), ["Cobra & Crane Prime Blade"]);
    }

    #[test]
    fn rows_of_tiles_stay_separate() {
        let words = [
            word("Sagek", 945, 343, 50, 20),
            word("Prime", 1001, 343, 50, 20),
            word("Blueprint", 960, 365, 78, 20),
            // Name on the tile below, one tile height further down.
            word("Ambulas", 933, 787, 70, 20),
            word("Arena", 1010, 787, 58, 20),
        ];
        let names = find_names(&words, 1080);
        assert_eq!(texts(&names), ["Sagek Prime Blueprint", "Ambulas Arena"]);
    }

    #[test]
    fn noise_words_are_ignored() {
        let words = [
            word("Sagek", 945, 343, 50, 20),
            word("Prime", 1001, 343, 50, 20),
            // Tiny specks and huge blobs from the item art.
            word("i", 980, 300, 3, 5),
            word("BBBB", 900, 100, 200, 120),
            word("—", 950, 330, 20, 12),
        ];
        let names = find_names(&words, 1080);
        assert_eq!(texts(&names), ["Sagek Prime"]);
    }

    fn name_at(left: i32, top: i32, right: i32, bottom: i32) -> TextGroup {
        TextGroup {
            text: String::new(),
            rect: Rect {
                left,
                top,
                right,
                bottom,
            },
            column_center: (left + right) / 2,
        }
    }

    #[test]
    fn count_is_taken_from_the_top_left_of_the_tile() {
        // Third row, first column: the tile starts at y 644.
        let name = name_at(104, 787, 237, 830);
        let words = [
            // Count of the tile to the right, and of the tile below.
            word("@3", 292, 650, 40, 21),
            word("95", 85, 872, 30, 21),
            // Digits read from the item art in the middle of the tile.
            word("7", 160, 700, 12, 18),
            // Count of this tile, read together with the check mark.
            word("@2", 85, 650, 40, 21),
        ];
        assert_eq!(find_count(&words, &name, 1080), Some(2));
    }

    #[test]
    fn tile_without_number_has_no_count() {
        let name = name_at(945, 343, 1057, 385);
        // The number belongs to the tile below, art digits are in the middle, and another
        // icon in the corner is read as a digit.
        let words = [
            word("@2", 915, 429, 40, 21),
            word("7", 990, 260, 12, 18),
            word("3", 916, 206, 20, 21),
        ];
        assert_eq!(find_count(&words, &name, 1080), None);
    }

    #[test]
    fn count_area_is_right_of_the_check_mark() {
        let area = count_area(&name_at(104, 787, 237, 830), 1080);
        assert_eq!(
            area,
            Rect {
                left: 111,
                top: 648,
                right: 176,
                bottom: 680
            }
        );
    }
}
