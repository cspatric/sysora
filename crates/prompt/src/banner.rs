use crate::style::{Style, mix};
use crate::text::visible_width;
use crate::theme::Theme;

pub(crate) const HEIGHT: usize = 6;

const LETTER_S: [&str; HEIGHT] =
    ["███████╗", "██╔════╝", "███████╗", "╚════██║", "███████║", "╚══════╝"];
const LETTER_Y: [&str; HEIGHT] =
    ["██╗   ██╗", "╚██╗ ██╔╝", " ╚████╔╝ ", "  ╚██╔╝  ", "   ██║   ", "   ╚═╝   "];
const LETTER_O: [&str; HEIGHT] =
    [" ██████╗ ", "██╔═══██╗", "██║   ██║", "██║   ██║", "╚██████╔╝", " ╚═════╝ "];
const LETTER_R: [&str; HEIGHT] =
    ["██████╗ ", "██╔══██╗", "██████╔╝", "██╔══██╗", "██║  ██║", "╚═╝  ╚═╝"];
const LETTER_A: [&str; HEIGHT] =
    [" █████╗ ", "██╔══██╗", "███████║", "██╔══██║", "██║  ██║", "╚═╝  ╚═╝"];

const LETTERS: [[&str; HEIGHT]; 6] = [LETTER_S, LETTER_Y, LETTER_S, LETTER_O, LETTER_R, LETTER_A];

const FROM: (u8, u8, u8) = (0, 215, 255);
const MIDDLE: (u8, u8, u8) = (70, 120, 255);
const TO: (u8, u8, u8) = (175, 95, 255);
const WHITE: (u8, u8, u8) = (255, 255, 255);
const SHINE_REACH: usize = 4;

pub(crate) fn rows() -> [String; HEIGHT] {
    std::array::from_fn(|row| LETTERS.iter().map(|letter| letter[row]).collect())
}

pub(crate) fn width() -> usize {
    LETTERS.iter().map(|letter| visible_width(letter[0])).sum()
}

pub(crate) fn shine_positions() -> impl Iterator<Item = usize> {
    (0..width() + 4 * HEIGHT).step_by(2)
}

fn gradient(column: usize, total: usize) -> (u8, u8, u8) {
    let half = total / 2;
    if column < half {
        mix(FROM, MIDDLE, column, half)
    } else {
        mix(MIDDLE, TO, column - half, total - half)
    }
}

fn signed(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

pub(crate) fn paint_row(theme: &Theme, row: &str, index: usize, shine: Option<usize>) -> String {
    let total = width();
    let mut painted = String::new();
    for (column, character) in row.chars().enumerate() {
        if character == ' ' {
            painted.push(' ');
            continue;
        }
        let mut color = gradient(column, total);
        if let Some(position) = shine {
            let diagonal = signed(position) - signed(index) * 2;
            let distance = (signed(column) - diagonal).unsigned_abs();
            let distance = usize::try_from(distance).unwrap_or(usize::MAX);
            if distance < SHINE_REACH {
                color = mix(color, WHITE, SHINE_REACH - distance, SHINE_REACH);
            }
        }
        let style = Style::new().rgb(color.0, color.1, color.2).bold();
        painted.push_str(&theme.painter().paint(style, &character.to_string()));
    }
    painted
}

#[cfg(test)]
mod tests {
    use super::{HEIGHT, gradient, paint_row, rows, shine_positions, width};
    use crate::capabilities::Capabilities;
    use crate::text::{strip_ansi, visible_width};
    use crate::theme::Theme;

    #[test]
    fn every_row_of_the_logo_has_the_same_width() {
        assert_eq!(width(), 50);
        for row in rows() {
            assert_eq!(visible_width(&row), 50, "{row}");
        }
    }

    #[test]
    fn the_logo_has_six_rows_and_the_letters_are_there() {
        let rows = rows();
        assert_eq!(rows.len(), HEIGHT);
        assert!(rows[0].starts_with("███████╗██╗   ██╗"));
        assert!(rows[5].ends_with("╚═╝  ╚═╝"));
    }

    #[test]
    fn without_color_the_row_is_unchanged() {
        let theme = Theme::new(&Capabilities::plain());
        let row = &rows()[2];
        assert_eq!(paint_row(&theme, row, 2, None), *row);
        assert_eq!(paint_row(&theme, row, 2, Some(10)), *row);
    }

    #[test]
    fn with_color_the_text_is_kept_and_spaces_are_not_painted() {
        let theme = Theme::new(&Capabilities::rich());
        let row = &rows()[1];
        let painted = paint_row(&theme, row, 1, None);
        assert_eq!(strip_ansi(&painted), *row);
        assert!(painted.contains("\u{1b}[1;38;2;"));
        assert!(!painted.contains(" \u{1b}[0m"));
    }

    #[test]
    fn the_shine_changes_the_colors_near_its_position() {
        let theme = Theme::new(&Capabilities::rich());
        let row = &rows()[0];
        let plain = paint_row(&theme, row, 0, None);
        let shining = paint_row(&theme, row, 0, Some(10));
        let far = paint_row(&theme, row, 0, Some(10_000));
        assert_ne!(plain, shining);
        assert_eq!(plain, far);
    }

    #[test]
    fn the_gradient_runs_from_cyan_through_blue_to_violet() {
        assert_eq!(gradient(0, 50), (0, 215, 255));
        assert_eq!(gradient(25, 50), (70, 120, 255));
        assert_eq!(gradient(50, 50), (175, 95, 255));
    }

    #[test]
    fn the_shine_sweeps_past_the_whole_logo() {
        let last = shine_positions().last().unwrap();
        assert!(last + 2 * (HEIGHT - 1) >= width());
    }
}
