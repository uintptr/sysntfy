//! The pictures of topics and messages.

use eframe::egui::{Align2, Color32, CornerRadius, FontId, Image, Response, Sense, Ui, Vec2};

use super::textures::Textures;

/// What to show for a topic or message, as long as there is no image.
pub struct Tile<'a> {
    /// Name of the topic.
    pub topic: &'a str,
    /// Emoji to show instead of the first letter of the topic.
    pub emoji: Option<&'a str>,
    /// Width and height, also of the image.
    pub size: f32,
}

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

/// Draw an emoji, or else the first letter of the topic.
fn show_tile(ui: &mut Ui, tile: &Tile<'_>, radius: CornerRadius) -> Response {
    let (place, response) = ui.allocate_exact_size(Vec2::splat(tile.size), Sense::hover());
    let color = color(tile.topic);
    let letter = || {
        let letters = tile.topic.chars().take(1);
        letters.flat_map(char::to_uppercase).collect()
    };
    let (fill, text, text_color) = match tile.emoji {
        Some(emoji) => (
            color.gamma_multiply(0.25),
            emoji.to_owned(),
            ui.visuals().text_color(),
        ),
        None => (color, letter(), Color32::WHITE),
    };
    ui.painter().rect_filled(place, radius, fill);
    ui.painter().text(
        place.center(),
        Align2::CENTER_CENTER,
        text,
        FontId::proportional(tile.size * 0.53),
        text_color,
    );
    response
}

/// Draw the picture of a topic or message.
///
/// # Arguments
///
/// * `ui` - Where to draw
/// * `url` - Address of the image, if there is one
/// * `tile` - What to show without an image, and until it is there
/// * `textures` - Where the image comes from
pub fn show_picture(
    ui: &mut Ui,
    url: Option<&str>,
    tile: &Tile<'_>,
    textures: &mut Textures,
) -> Response {
    let radius = CornerRadius::from(tile.size / 4.0);
    match url.and_then(|url| textures.get(url)) {
        Some(texture) => {
            let size = Vec2::splat(tile.size);
            let image = Image::new(texture).max_size(size).corner_radius(radius);
            ui.add_sized(size, image)
        }
        None => show_tile(ui, tile, radius),
    }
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
