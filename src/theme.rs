//! Look of the window: the font, sizes, and colors that macOS uses, in light and dark.

use std::{fs, sync::Arc};

use eframe::egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, RichText,
    Stroke, Style, TextStyle, Theme, vec2,
};

/// San Francisco, the variable font of macOS. Other systems keep the font bundled with egui.
const SYSTEM_FONT: &str = "/System/Library/Fonts/SFNS.ttf";

/// Text sizes in points.
const TEXT_SIZES: [(TextStyle, f32); 5] = [
    (TextStyle::Heading, 20.0),
    (TextStyle::Body, 15.0),
    (TextStyle::Button, 14.0),
    (TextStyle::Monospace, 14.0),
    (TextStyle::Small, 13.0),
];

/// San Francisco spaces its letters for a text size: 28 by default, which is too tight here, and
/// at least 17, which is too loose without the spacing table that only Apple's own software uses.
const TEXT_OPTICAL_SIZE: f32 = 21.0;
/// Weight of titles; 400 is regular and 700 is bold.
const SEMIBOLD: f32 = 600.0;

/// Fill of switches and of the main button, dark enough for white text.
const STRONG_ACCENT: Color32 = Color32::from_rgb(51, 133, 116);

struct Palette {
    window: Color32,
    card: Color32,
    field: Color32,
    button: Color32,
    button_hovered: Color32,
    button_pressed: Color32,
    text: Color32,
    secondary_text: Color32,
    accent: Color32,
}

const DARK: Palette = Palette {
    window: Color32::from_rgb(30, 30, 30),
    card: Color32::from_rgb(44, 44, 46),
    field: Color32::from_rgb(20, 20, 21),
    button: Color32::from_rgb(72, 72, 74),
    button_hovered: Color32::from_rgb(86, 86, 89),
    button_pressed: Color32::from_rgb(99, 99, 102),
    text: Color32::from_rgb(235, 235, 240),
    secondary_text: Color32::from_rgb(160, 160, 166),
    accent: Color32::from_rgb(86, 189, 168),
};

const LIGHT: Palette = Palette {
    window: Color32::from_rgb(242, 242, 247),
    card: Color32::WHITE,
    field: Color32::WHITE,
    button: Color32::from_rgb(222, 222, 227),
    button_hovered: Color32::from_rgb(209, 209, 214),
    button_pressed: Color32::from_rgb(196, 196, 202),
    text: Color32::from_rgb(29, 29, 31),
    secondary_text: Color32::from_rgb(104, 104, 110),
    accent: Color32::from_rgb(38, 112, 97),
};

fn customize(style: &mut Style, palette: &Palette) {
    for (text_style, size) in TEXT_SIZES {
        if let Some(font) = style.text_styles.get_mut(&text_style) {
            *font = FontId::new(size, font.family.clone());
        }
    }
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(12.0, 4.0);
    style.spacing.interact_size.y = 26.0;

    let visuals = &mut style.visuals;
    visuals.panel_fill = palette.window;
    visuals.window_fill = palette.card;
    visuals.faint_bg_color = palette.card;
    visuals.extreme_bg_color = palette.field;
    visuals.weak_text_color = Some(palette.secondary_text);
    visuals.hyperlink_color = palette.accent;
    visuals.selection.bg_fill = STRONG_ACCENT;
    visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    let widgets = &mut visuals.widgets;
    for (widget, fill) in [
        (&mut widgets.noninteractive, palette.window),
        (&mut widgets.inactive, palette.button),
        (&mut widgets.hovered, palette.button_hovered),
        (&mut widgets.active, palette.button_pressed),
        (&mut widgets.open, palette.button),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::NONE;
        widget.fg_stroke.color = palette.text;
        widget.corner_radius = CornerRadius::same(7);
        widget.expansion = 0.0;
    }
}

/// Use the system font and colors. Call once, before the first frame.
pub fn apply(ctx: &Context) {
    if let Ok(font) = fs::read(SYSTEM_FONT) {
        let mut fonts = FontDefinitions::default();
        fonts
            .font_data
            .insert("system".to_owned(), Arc::new(FontData::from_owned(font)));
        // The bundled fonts stay behind it, for characters that it lacks.
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "system".to_owned());
        ctx.set_fonts(fonts);
    }
    ctx.style_mut_of(Theme::Dark, |style| customize(style, &DARK));
    ctx.style_mut_of(Theme::Light, |style| customize(style, &LIGHT));
}

/// Text in the regular weight.
///
/// Fonts without the variations used here, and in [`semibold`], ignore them.
pub fn regular<S>(text: S) -> RichText
where
    S: Into<String>,
{
    RichText::new(text).variation("opsz", TEXT_OPTICAL_SIZE)
}

/// Text in the heavier weight of titles.
pub fn semibold<S>(text: S) -> RichText
where
    S: Into<String>,
{
    regular(text).variation("wght", SEMIBOLD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_themes_get_readable_sizes_and_their_own_colors() {
        let ctx = Context::default();

        apply(&ctx);

        for (theme, palette) in [(Theme::Dark, DARK), (Theme::Light, LIGHT)] {
            let style = ctx.style_of(theme);
            assert_eq!(style.visuals.panel_fill, palette.window);
            for (text_style, size) in TEXT_SIZES {
                assert_eq!(style.text_styles.get(&text_style).unwrap().size, size);
            }
        }
    }
}
