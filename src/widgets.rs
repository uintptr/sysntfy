//! Parts shared by several pages.

use eframe::egui::{Button, Color32, Response, Stroke, Ui, Vec2, pos2};

/// Color of errors and urgent messages, readable on light and dark backgrounds.
pub const ALERT_COLOR: Color32 = Color32::from_rgb(224, 82, 60);

/// Size of a trash can button.
pub const TRASH_SIZE: Vec2 = Vec2::splat(20.0);
/// Lines that form a trash can, as horizontal and vertical offsets from its center.
const TRASH_CAN: [&[(f32, f32)]; 5] = [
    // Handle, lid, and can.
    &[(-2.0, -4.0), (-2.0, -6.0), (2.0, -6.0), (2.0, -4.0)],
    &[(-5.5, -4.0), (5.5, -4.0)],
    &[(-4.0, -4.0), (-3.5, 6.0), (3.5, 6.0), (4.0, -4.0)],
    // Ribs.
    &[(-1.3, -1.5), (-1.3, 3.5)],
    &[(1.3, -1.5), (1.3, 3.5)],
];

/// Draw a trash can button of [`TRASH_SIZE`] at the current position.
pub fn trash_button(ui: &mut Ui) -> Response {
    let response = ui
        .add_sized(TRASH_SIZE, Button::new("").frame_when_inactive(false))
        .on_hover_text("Delete");
    let center = response.rect.center();
    let color = if response.hovered() {
        ALERT_COLOR
    } else {
        ui.visuals().weak_text_color()
    };
    for line in TRASH_CAN {
        let points = line
            .iter()
            .map(|(x, y)| pos2(center.x + x, center.y + y))
            .collect();
        ui.painter().line(points, Stroke::new(1.2, color));
    }
    response
}
