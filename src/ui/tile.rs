//! The picture of a message that has no icon of its own.

use eframe::egui::{Align2, Color32, FontId, Response, Sense, Ui, Vec2};

/// Size of a tile, and of the icons that take its place.
pub const TILE_SIZE: Vec2 = Vec2::splat(32.0);
/// Radius of the corners of a tile.
pub const TILE_RADIUS: u8 = 8;

/// The same colors as in the macOS app, dark enough for a white letter.
const COLORS: [Color32; 8] = [
    Color32::from_rgb(0, 122, 255),
    Color32::from_rgb(175, 82, 222),
    Color32::from_rgb(255, 149, 0),
    Color32::from_rgb(48, 176, 199),
    Color32::from_rgb(255, 45, 85),
    Color32::from_rgb(52, 199, 89),
    Color32::from_rgb(88, 86, 214),
    Color32::from_rgb(162, 132, 94),
];

/// The color of a topic, which is always the same, and also the same as in the macOS app.
fn color(topic: &str) -> Color32 {
    // Python integers grow as needed, but these are meant to overflow.
    let sum = topic.bytes().fold(0_u64, |sum, byte| {
        sum.wrapping_mul(31).wrapping_add(u64::from(byte))
    });
    let index = usize::try_from(sum % 8).unwrap_or_default();
    COLORS.get(index).copied().unwrap_or_default()
}

/// Draw the picture of a topic: an emoji, or else the first letter of the topic.
///
/// # Arguments
///
/// * `ui` - Where to draw
/// * `topic` - Name of the topic
/// * `emoji` - Emoji to show instead of the letter
pub fn topic_tile(ui: &mut Ui, topic: &str, emoji: Option<&str>) -> Response {
    let (tile, response) = ui.allocate_exact_size(TILE_SIZE, Sense::hover());
    let color = color(topic);
    let letter = || topic.chars().take(1).flat_map(char::to_uppercase).collect();
    let (fill, text, text_color) = match emoji {
        Some(emoji) => (
            color.gamma_multiply(0.25),
            emoji.to_owned(),
            ui.visuals().text_color(),
        ),
        None => (color, letter(), Color32::WHITE),
    };
    ui.painter().rect_filled(tile, TILE_RADIUS, fill);
    ui.painter().text(
        tile.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(17.0),
        text_color,
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_have_the_same_color_as_on_macos() {
        // The sum for "a" is 97, and the one for "ab" is 97 * 31 + 98 = 3105.
        assert_eq!(color("a"), COLORS[1]);
        assert_eq!(color("ab"), COLORS[1]);
        assert_eq!(color("b"), COLORS[2]);
        // The sum of a long name overflows.
        assert!(COLORS.contains(&color(&"x".repeat(64))));
    }
}
