import AppKit

/// Draws the menu bar icon: the ntfy logo, with the unread count in a red bubble.
///
/// The logo is `web/src/img/ntfy.svg` from <https://github.com/binwiederhier/ntfy>, used under the
/// Apache License 2.0 in `assets/ntfy-LICENSE`.
@MainActor
enum MenuBarIcon {
    /// Tallest picture that fits in the menu bar, in points like every length below.
    private static let height: CGFloat = 22
    private static let logoSize: CGFloat = 18
    private static let badgeHeight: CGFloat = 12
    /// The bubble covers the top-right corner of the logo and sticks out of it.
    private static let badgeLeft: CGFloat = 11
    private static let badgePadding: CGFloat = 2.5
    private static let offlineOpacity: CGFloat = 0.4
    /// Highest count that fits; larger ones are shown as "99+".
    private static let maxCount = 99

    private static let logo = Bundle.main.image(forResource: "ntfy.svg")

    /// Draw the icon.
    ///
    /// - Parameters:
    ///   - count: Number of unread messages
    ///   - isOnline: Whether the server is reachable; the logo is faded if not
    ///   - minWidth: Adds empty room on the right if the icon would be narrower than this
    static func draw(count: Int, isOnline: Bool, minWidth: CGFloat = 0) -> NSImage {
        let font = NSFont.boldSystemFont(ofSize: 9)
        let label = NSAttributedString(
            string: count > maxCount ? "\(maxCount)+" : "\(count)",
            attributes: [.font: font, .foregroundColor: NSColor.white])
        let labelWidth = label.size().width
        // Never narrower than tall, so that a single digit gets a circle.
        let badge = NSRect(
            x: badgeLeft, y: height - badgeHeight,
            width: max(labelWidth + 2 * badgePadding, badgeHeight), height: badgeHeight)
        let width = max(count > 0 ? badge.maxX : logoSize, minWidth)
        let logo = logo
        // AppKit runs this for every display it draws on, so the icon is sharp on all of them.
        return NSImage(size: NSSize(width: width, height: height), flipped: false) { _ in
            logo?.draw(
                in: NSRect(
                    x: 0, y: (height - logoSize) / 2, width: logoSize, height: logoSize),
                from: .zero, operation: .sourceOver, fraction: isOnline ? 1 : offlineOpacity)
            if count > 0 {
                NSColor.systemRed.setFill()
                NSBezierPath(
                    roundedRect: badge, xRadius: badgeHeight / 2, yRadius: badgeHeight / 2
                ).fill()
                // Center the digits themselves: the line also has room for descenders below them.
                label.draw(
                    at: NSPoint(
                        x: badge.midX - labelWidth / 2,
                        y: badge.midY - font.capHeight / 2 + font.descender))
            }
            return true
        }
    }
}
