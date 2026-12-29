//! Draws the dock tile: the ntfy logo with the unread count below it, in the style of an LCD.

use super::Face;

/// Width and height of the tile in pixels. Window Maker tiles are 64 pixels with a border.
pub const FACE_SIZE: u16 = 56;

/// Red, green, and blue components.
pub type Rgb = (u8, u8, u8);

const BACKGROUND: Rgb = (16, 20, 22);
const SHADOW: Rgb = (0, 0, 0);
const HIGHLIGHT: Rgb = (190, 190, 190);
const IDLE: Rgb = (40, 92, 90);
const ACTIVE: Rgb = (64, 224, 208);
const URGENT: Rgb = (255, 96, 72);
const OFFLINE: Rgb = (96, 96, 96);

/// A monochrome picture: one string per row, with `#` for every lit dot.
type Glyph = [&'static str];

/// The ntfy logo, redrawn from `assets/ntfy.svg` so that it is sharp in one color at this size.
const LOGO: &Glyph = &[
    "...########################...",
    ".############################.",
    ".############################.",
    "#####....................#####",
    "####......................####",
    "###........................###",
    "###...###..................###",
    "###...####.................###",
    "###....####................###",
    "###.....####...............###",
    "###......####..............###",
    "###.......####.............###",
    "###......####..............###",
    "###.....####...............###",
    "###....####................###",
    "###...####.....########....###",
    "###...###......########....###",
    "###........................###",
    "####......................####",
    "#####....................#####",
    "#############################.",
    "#############################.",
    "###########################...",
    "#######.......................",
    "####..........................",
    "##............................",
];

const LOGO_WIDTH: u16 = 30;
const LOGO_SCALE: u16 = 1;
const LOGO_LEFT: u16 = (FACE_SIZE - LOGO_WIDTH * LOGO_SCALE) / 2;
const LOGO_TOP: u16 = 3;

const DIGIT_WIDTH: u16 = 5;
const DIGIT_HEIGHT: u16 = 7;
const DIGIT_SCALE: u16 = 3;
const DIGIT_SPACING: u16 = 2;
/// Distance between the left edges of neighboring digits.
const DIGIT_ADVANCE: u16 = DIGIT_WIDTH * DIGIT_SCALE + DIGIT_SPACING;
const DIGIT_TOP: u16 = FACE_SIZE - DIGIT_HEIGHT * DIGIT_SCALE - 4;

/// The finished picture, as rows of pixels.
pub struct Canvas {
    rows: Vec<[Rgb; FACE_SIZE as usize]>,
}

fn digit_glyph(character: char) -> &'static Glyph {
    match character {
        '0' => &[
            ".###.", "#...#", "#..##", "#.#.#", "##..#", "#...#", ".###.",
        ],
        '1' => &[
            "..#..", ".##..", "..#..", "..#..", "..#..", "..#..", ".###.",
        ],
        '2' => &[
            ".###.", "#...#", "....#", "..##.", ".#...", "#....", "#####",
        ],
        '3' => &[
            ".###.", "#...#", "....#", "..##.", "....#", "#...#", ".###.",
        ],
        '4' => &[
            "...#.", "..##.", ".#.#.", "#..#.", "#####", "...#.", "...#.",
        ],
        '5' => &[
            "#####", "#....", "####.", "....#", "....#", "#...#", ".###.",
        ],
        '6' => &[
            "..##.", ".#...", "#....", "####.", "#...#", "#...#", ".###.",
        ],
        '7' => &[
            "#####", "....#", "...#.", "..#..", ".#...", ".#...", ".#...",
        ],
        '8' => &[
            ".###.", "#...#", "#...#", ".###.", "#...#", "#...#", ".###.",
        ],
        '9' => &[
            ".###.", "#...#", "#...#", ".####", "....#", "...#.", ".##..",
        ],
        '+' => &[
            ".....", "..#..", "..#..", "#####", "..#..", "..#..", ".....",
        ],
        _ => &[],
    }
}

impl Canvas {
    fn new() -> Self {
        let mut canvas = Self {
            rows: vec![[BACKGROUND; FACE_SIZE as usize]; usize::from(FACE_SIZE)],
        };
        // A dark top-left and light bottom-right edge make the screen look sunken.
        for offset in 0..FACE_SIZE {
            canvas.set(offset, FACE_SIZE - 1, HIGHLIGHT);
            canvas.set(FACE_SIZE - 1, offset, HIGHLIGHT);
            canvas.set(offset, 0, SHADOW);
            canvas.set(0, offset, SHADOW);
        }
        canvas
    }

    /// Set one pixel. `get_mut` returns `None` outside the canvas, where indexing would panic.
    fn set(&mut self, x: u16, y: u16, color: Rgb) {
        if let Some(pixel) = self
            .rows
            .get_mut(usize::from(y))
            .and_then(|row| row.get_mut(usize::from(x)))
        {
            *pixel = color;
        }
    }

    /// Draw a glyph with every dot enlarged to a square of `scale` pixels.
    fn draw(&mut self, glyph: &Glyph, scale: u16, (left, top): (u16, u16), color: Rgb) {
        let step = usize::from(scale);
        for (dot_top, row) in (top..).step_by(step).zip(glyph) {
            for (dot_left, dot) in (left..).step_by(step).zip(row.chars()) {
                if dot == '#' {
                    for y in (dot_top..).take(step) {
                        for x in (dot_left..).take(step) {
                            self.set(x, y, color);
                        }
                    }
                }
            }
        }
    }

    /// Iterate over all pixels as `(x, y, color)`.
    pub fn pixels(&self) -> impl Iterator<Item = (u16, u16, Rgb)> {
        (0..)
            .zip(&self.rows)
            .flat_map(|(y, row)| (0..).zip(row).map(move |(x, color)| (x, y, *color)))
    }
}

impl Face {
    fn color(self) -> Rgb {
        match self {
            Self { online: false, .. } => OFFLINE,
            Self { unread: 0, .. } => IDLE,
            Self { urgent: true, .. } => URGENT,
            Self { .. } => ACTIVE,
        }
    }

    /// Draw the tile.
    pub fn render(self) -> Canvas {
        let mut canvas = Canvas::new();
        let color = self.color();
        canvas.draw(LOGO, LOGO_SCALE, (LOGO_LEFT, LOGO_TOP), color);

        let label = self.count_label();
        let label_width = label
            .chars()
            .fold(0_u16, |width, _| width.saturating_add(DIGIT_ADVANCE))
            .saturating_sub(DIGIT_SPACING);
        let label_left = FACE_SIZE.saturating_sub(label_width) / 2;
        let positions = (label_left..).step_by(usize::from(DIGIT_ADVANCE));
        for (left, character) in positions.zip(label.chars()) {
            canvas.draw(
                digit_glyph(character),
                DIGIT_SCALE,
                (left, DIGIT_TOP),
                color,
            );
        }
        canvas
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn face(unread: u32, urgent: bool, online: bool) -> Face {
        Face {
            unread,
            urgent,
            online,
        }
    }

    #[test]
    fn color_reflects_the_most_important_state() {
        assert_eq!(face(3, true, false).color(), OFFLINE);
        assert_eq!(face(0, false, true).color(), IDLE);
        assert_eq!(face(3, false, true).color(), ACTIVE);
        assert_eq!(face(3, true, true).color(), URGENT);
    }

    #[test]
    fn logo_is_centered_above_the_count() {
        assert!(LOGO.iter().all(|row| row.len() == usize::from(LOGO_WIDTH)));

        let canvas = face(0, false, true).render();
        let lit = |row: u16| {
            canvas
                .pixels()
                .filter(move |(_, y, color)| *y == row && *color == IDLE)
                .count()
        };

        // The first row of the logo has 24 dots. The row above the count is empty.
        assert_eq!(lit(LOGO_TOP), 24);
        assert_eq!(lit(DIGIT_TOP - 1), 0);
    }

    #[test]
    fn every_label_fits_inside_the_border() {
        for unread in [0, 8, 88, 100] {
            let canvas = face(unread, false, true).render();
            assert_eq!(canvas.pixels().count(), usize::from(FACE_SIZE).pow(2));
            let last = FACE_SIZE - 1;
            for (x, y, color) in canvas.pixels() {
                if x == 0 || y == 0 || x == last || y == last {
                    assert!([SHADOW, HIGHLIGHT].contains(&color), "{unread}: {x},{y}");
                }
            }
        }
    }
}
