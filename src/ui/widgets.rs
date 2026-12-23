//! Parts shared by several pages.

use eframe::egui::{
    Button, Color32, Response, Sense, Stroke, StrokeKind, Ui, Vec2, lerp, pos2, vec2,
};

/// Color of errors and urgent messages, readable on light and dark backgrounds.
pub const ALERT_COLOR: Color32 = Color32::from_rgb(224, 82, 60);

const SWITCH_SIZE: Vec2 = vec2(36.0, 21.0);

/// Size of a trash can button.
pub const TRASH_SIZE: Vec2 = Vec2::splat(26.0);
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

/// Draw an on/off switch at the current position, and flip `on` when it is clicked.
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    let response = ui.allocate_response(SWITCH_SIZE, Sense::click());
    if response.clicked() {
        *on = !*on;
    }
    // Between 0 and 1 while the knob slides to the other side.
    let position = ui.ctx().animate_bool_responsive(response.id, *on);
    let visuals = ui.visuals();
    let fill = if *on {
        visuals.selection.bg_fill
    } else {
        visuals.widgets.inactive.bg_fill
    };
    let track = response.rect;
    let radius = track.height() / 2.0;
    ui.painter().rect_filled(track, radius, fill);
    if response.has_focus() {
        let ring = Stroke::new(2.0, visuals.hyperlink_color);
        ui.painter()
            .rect_stroke(track, radius, ring, StrokeKind::Outside);
    }
    let knob_x = lerp((track.left() + radius)..=(track.right() - radius), position);
    ui.painter()
        .circle_filled(pos2(knob_x, track.center().y), radius - 2.0, Color32::WHITE);
    response
}
