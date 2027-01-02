import SwiftUI
import SysntfyCore

/// The picture of a topic or of a message: an image from the web, or a ``TopicTile`` if there is
/// none, and until it is there.
public struct TopicPicture: View {
    private let images: ImageLoader
    private let url: URL?
    private let tile: TopicTile
    private let size: CGFloat

    /// - Parameters:
    ///   - images: Where the image comes from
    ///   - url: Address of the image, if there is one
    ///   - topic: Name of the topic
    ///   - emoji: What the tile shows instead of the first letter of the topic
    ///   - size: Width and height
    public init(
        images: ImageLoader, url: URL?, topic: String, emoji: String? = nil, size: CGFloat
    ) {
        (self.images, self.url, self.size) = (images, url, size)
        tile = TopicTile(topic: topic, emoji: emoji, size: size)
    }

    public var body: some View {
        if let url {
            WebImage(images: images, url: url, maxHeight: size) { tile }
                .frame(width: size, height: size)
                .clipShape(.rect(cornerRadius: size / 4, style: .continuous))
        } else {
            tile
        }
    }
}
