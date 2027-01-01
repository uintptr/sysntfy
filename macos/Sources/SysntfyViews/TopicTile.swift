import SwiftUI

/// The picture of a topic, in a color that it always has: an emoji, or else its first letter.
public struct TopicTile: View {
    private let topic: String
    private let emoji: String?
    private let size: CGFloat

    public init(topic: String, emoji: String? = nil, size: CGFloat = 32) {
        self.topic = topic
        self.emoji = emoji
        self.size = size
    }

    private static let colors: [Color] = [
        .blue, .purple, .orange, .teal, .pink, .green, .indigo, .brown,
    ]

    private var color: Color {
        // Not `hashValue`, which changes every time the app starts. `&*` and `&+` may overflow.
        let sum = topic.utf8.reduce(UInt(0)) { $0 &* 31 &+ UInt($1) }
        return Self.colors[Int(sum % UInt(Self.colors.count))]
    }

    public var body: some View {
        ZStack {
            let shape = RoundedRectangle(cornerRadius: size / 4, style: .continuous)
            if let emoji {
                shape.fill(color.opacity(0.25))
                Text(emoji).font(.system(size: size * 0.55))
            } else {
                shape.fill(color.gradient)
                Text(topic.prefix(1).uppercased())
                    .font(.system(size: size * 0.5, weight: .semibold, design: .rounded))
                    .foregroundStyle(.white)
            }
        }
        .frame(width: size, height: size)
        // Like the icon of an app, it looks the same in dark mode. The colors of dark mode are too
        // pale for a white letter.
        .environment(\.colorScheme, .light)
        // The name of the topic is next to it.
        .accessibilityHidden(true)
    }
}
