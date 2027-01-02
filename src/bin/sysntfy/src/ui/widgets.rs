//! Parts shared by several pages.

use std::f32::consts::{PI, TAU};

use eframe::egui::{
    Button, Color32, Response, Sense, Stroke, StrokeKind, Ui, Vec2, lerp, pos2, remap, vec2,
};

/// Color of errors and urgent messages, readable on light and dark backgrounds.
pub const ALERT_COLOR: Color32 = Color32::from_rgb(224, 82, 60);

/// Size of an on/off switch.
pub const SWITCH_SIZE: Vec2 = vec2(36.0, 21.0);

/// Size of an icon button.
pub const ICON_BUTTON_SIZE: Vec2 = Vec2::splat(26.0);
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
/// A check mark, in the same way.
const CHECK_MARK: [(f32, f32); 3] = [(-3.0, 0.3), (-0.9, 2.5), (3.2, -2.3)];

/// The picture on an icon button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    /// A trash can, which turns red under the mouse.
    Trash,
    /// A check mark in a circle.
    Check,
    /// A gear.
    Gear,
    /// A crescent moon, for something that is on or off.
    Moon {
        /// Whether to highlight the button.
        on: bool,
    },
}

/// The point on a circle in the direction of an angle.
fn on_circle(center: Vec2, radius: f32, angle: f32) -> Vec2 {
    let (sin, cos) = angle.sin_cos();
    vec2(center.x + radius * cos, center.y + radius * sin)
}

/// Points on part of a circle, in steps that are too short to see.
fn arc(center: Vec2, radius: f32, from: f32, to: f32) -> impl Iterator<Item = Vec2> {
    (0_u8..=24).map(move |step| {
        let angle = remap(f32::from(step), 0.0..=24.0, from..=to);
        on_circle(center, radius, angle)
    })
}

/// The lines of an icon, as offsets from its center.
fn icon_lines(icon: Icon) -> Vec<Vec<Vec2>> {
    let circle = |radius| arc(Vec2::ZERO, radius, 0.0, TAU).collect();
    match icon {
        Icon::Trash => TRASH_CAN
            .iter()
            .map(|line| line.iter().copied().map(Vec2::from).collect())
            .collect(),
        Icon::Check => vec![circle(6.5), CHECK_MARK.map(Vec2::from).to_vec()],
        Icon::Gear => {
            // Eight teeth: two points on the outer circle, then two on the inner one.
            let edge = (0_u8..=32).map(|step| {
                let radius = if step % 4 < 2 { 6.8 } else { 5.0 };
                on_circle(Vec2::ZERO, radius, f32::from(step) * TAU / 32.0)
            });
            vec![edge.collect(), circle(2.2)]
        }
        Icon::Moon { .. } => {
            // A circle without the part that a second one covers, up and to the right of it. They
            // cross at these angles, measured from the line between their centers.
            const OUTER_ANGLE: f32 = 0.974;
            const INNER_ANGLE: f32 = 1.452;
            let up_right = -PI / 4.0;
            let outer = arc(
                Vec2::ZERO,
                6.0,
                up_right + OUTER_ANGLE,
                up_right + TAU - OUTER_ANGLE,
            );
            let inner = arc(
                vec2(2.8, -2.8),
                5.0,
                up_right + PI + INNER_ANGLE,
                up_right + PI - INNER_ANGLE,
            );
            vec![outer.chain(inner).collect()]
        }
    }
}

/// Draw a button of [`ICON_BUTTON_SIZE`] at the current position.
///
/// # Arguments
///
/// * `ui` - Where to draw
/// * `icon` - Picture on the button
/// * `hint` - What the button does, shown while the mouse is on it
pub fn icon_button(ui: &mut Ui, icon: Icon, hint: &str) -> Response {
    let on = icon == Icon::Moon { on: true };
    let button = Button::new("").selected(on).frame_when_inactive(on);
    let response = ui.add_sized(ICON_BUTTON_SIZE, button).on_hover_text(hint);
    let visuals = ui.visuals();
    let color = match (icon, response.hovered()) {
        (Icon::Moon { on: true }, _) => visuals.selection.stroke.color,
        (Icon::Trash, true) => ALERT_COLOR,
        (Icon::Check | Icon::Gear | Icon::Moon { on: false }, true) => visuals.text_color(),
        (_, false) => visuals.weak_text_color(),
    };
    let center = response.rect.center();
    for line in icon_lines(icon) {
        let points = line
            .into_iter()
            .map(|offset| pos2(center.x + offset.x, center.y + offset.y))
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
