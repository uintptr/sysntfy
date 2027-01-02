//! Draws the menu bar icon: the ntfy logo, with the unread count in a red bubble.

use block2::RcBlock;
use objc2::{
    AllocAnyThread,
    rc::Retained,
    runtime::{AnyObject, Bool},
};
use objc2_app_kit::{
    NSAttributedStringNSStringDrawing, NSBezierPath, NSColor, NSCompositingOperation, NSFont,
    NSFontAttributeName, NSForegroundColorAttributeName, NSImage,
};
use objc2_foundation::{
    NSAttributedString, NSData, NSDictionary, NSPoint, NSRect, NSSize, NSString,
};

use super::Face;

/// Unmodified `web/src/img/ntfy.svg` from <https://github.com/binwiederhier/ntfy>, used under the
/// Apache License 2.0 in `assets/ntfy-LICENSE`.
const LOGO: &[u8] = include_bytes!("../../../../../assets/ntfy.svg");

/// Tallest picture that fits in the menu bar, in points like every length below.
const ICON_HEIGHT: f64 = 22.0;
const LOGO_SIZE: f64 = 18.0;
const BADGE_HEIGHT: f64 = 12.0;
/// The bubble covers the top-right corner of the logo and sticks out of it.
const BADGE_LEFT: f64 = 11.0;
const BADGE_PADDING: f64 = 2.5;
const FONT_SIZE: f64 = 9.0;
const OFFLINE_OPACITY: f64 = 0.4;

/// The red bubble. `AppKit` measures upward, from the bottom-left corner.
struct Badge {
    text: Retained<NSAttributedString>,
    text_origin: NSPoint,
    frame: NSRect,
}

impl Badge {
    fn new(label: &str) -> Self {
        let font = NSFont::boldSystemFontOfSize(FONT_SIZE);
        let color = NSColor::whiteColor();
        let values: [&AnyObject; 2] = [&font, &color];
        // SAFETY: both names are constants that AppKit defines before `main` runs, and their
        // values have the types it documents: a font and a color.
        let text = unsafe {
            NSAttributedString::initWithString_attributes(
                NSAttributedString::alloc(),
                &NSString::from_str(label),
                Some(&NSDictionary::from_slices(
                    &[NSFontAttributeName, NSForegroundColorAttributeName],
                    &values,
                )),
            )
        };
        let text_width = text.size().width;
        // Never narrower than tall, so that a single digit gets a circle.
        let width = (text_width + 2.0 * BADGE_PADDING).max(BADGE_HEIGHT);
        let bottom = ICON_HEIGHT - BADGE_HEIGHT;
        Self {
            text,
            // Center the digits themselves: the line also has room for descenders below them.
            text_origin: NSPoint::new(
                BADGE_LEFT + (width - text_width) / 2.0,
                bottom + (BADGE_HEIGHT - font.capHeight()) / 2.0 + font.descender(),
            ),
            frame: NSRect::new(
                NSPoint::new(BADGE_LEFT, bottom),
                NSSize::new(width, BADGE_HEIGHT),
            ),
        }
    }

    fn draw(&self) {
        let radius = BADGE_HEIGHT / 2.0;
        NSColor::systemRedColor().setFill();
        NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(self.frame, radius, radius).fill();
        self.text.drawAtPoint(self.text_origin);
    }
}

/// Draw the icon, or return `None` if macOS cannot read the logo.
///
/// # Arguments
///
/// * `face` - What to show; the logo is faded while the server is unreachable
pub fn draw(face: Face) -> Option<Retained<NSImage>> {
    let logo = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(LOGO))?;
    let logo_frame = NSRect::new(
        NSPoint::new(0.0, (ICON_HEIGHT - LOGO_SIZE) / 2.0),
        NSSize::new(LOGO_SIZE, LOGO_SIZE),
    );
    let opacity = if face.online { 1.0 } else { OFFLINE_OPACITY };
    let badge = (face.unread > 0).then(|| Badge::new(&face.count_label()));
    let width = badge
        .as_ref()
        .map_or(LOGO_SIZE, |badge| badge.frame.max().x);
    // AppKit calls this block for every display it draws on, so the icon is sharp on all of them.
    let draw_contents = RcBlock::new(move |_: NSRect| {
        logo.drawInRect_fromRect_operation_fraction(
            logo_frame,
            NSRect::ZERO,
            NSCompositingOperation::SourceOver,
            opacity,
        );
        if let Some(badge) = &badge {
            badge.draw();
        }
        Bool::YES
    });
    Some(NSImage::imageWithSize_flipped_drawingHandler(
        NSSize::new(width, ICON_HEIGHT),
        false,
        &draw_contents,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn width(unread: u32) -> f64 {
        let face = Face {
            unread,
            urgent: false,
            online: true,
        };
        draw(face).unwrap().size().width
    }

    #[test]
    fn bubble_is_a_circle_for_single_digits() {
        assert_eq!(width(0), LOGO_SIZE);
        for unread in 1..=9 {
            assert_eq!(width(unread), BADGE_LEFT + BADGE_HEIGHT, "{unread}");
        }
    }

    #[test]
    fn bubble_widens_for_longer_counts() {
        assert!(width(42) > width(1));
        assert!(width(100) > width(42));
        assert_eq!(width(100), width(5000));
    }
}
