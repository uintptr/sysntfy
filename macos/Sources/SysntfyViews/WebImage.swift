import SwiftUI
import SysntfyCore

/// An image from the web, or a placeholder until it is there. It is never enlarged.
public struct WebImage<Placeholder: View>: View {
    private let images: ImageLoader
    private let url: URL
    private let maxHeight: CGFloat
    private let placeholder: Placeholder
    @State private var image: CGImage?
    /// On the iPhone, this changes when the user comes back to the app.
    @Environment(\.scenePhase) private var phase

    /// What makes it load the image: another address, or a new chance after a failure.
    private struct Attempt: Equatable {
        let url: URL
        let phase: ScenePhase
    }

    public init(
        images: ImageLoader, url: URL, maxHeight: CGFloat,
        @ViewBuilder placeholder: () -> Placeholder
    ) {
        self.images = images
        self.url = url
        self.maxHeight = maxHeight
        self.placeholder = placeholder()
    }

    public var body: some View {
        ZStack {
            if let image {
                Image(decorative: image, scale: 1)
                    .resizable()
                    .scaledToFit()
                    .frame(
                        maxWidth: CGFloat(image.width),
                        maxHeight: min(maxHeight, CGFloat(image.height)))
            } else {
                placeholder
            }
        }
        .task(id: Attempt(url: url, phase: phase)) {
            #if os(iOS)
                // iOS is about to stop the app, which would only break the connection.
                guard phase != .background else { return }
            #endif
            image = await images.image(at: url)
        }
    }
}
