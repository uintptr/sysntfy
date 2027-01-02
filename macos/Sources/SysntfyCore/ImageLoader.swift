import Foundation
import ImageIO
import OSLog

/// Downloads, caches, and decodes the icons and pictures of messages and topics.
///
/// An actor is an object that only does one thing at a time, away from the user interface.
public actor ImageLoader {
    /// Why an image cannot be shown.
    enum Failure: Error {
        case tooLarge
        case unreadable
    }

    /// How large images can be.
    struct Limits {
        let downloadBytes: Int
        /// Stops a small file from becoming a huge picture in memory.
        let side: Int
        /// Pictures are scaled down to this size before they are shown.
        let thumbnailSide: Int

        static let app = Limits(downloadBytes: 8 << 20, side: 10_000, thumbnailSide: 800)
        /// The extension that changes notifications may only use 24 MB of memory. If it needs more,
        /// iOS ends it, and shows the notification without its text.
        static let notification = Limits(downloadBytes: 1 << 20, side: 1024, thumbnailSide: 180)
    }

    private static let session = URLSession.ephemeral(silence: 30, total: 30)
    /// A notification only has a few seconds.
    private static let quickSession = URLSession.ephemeral(silence: 5, total: 5)
    private static let logger = Logger(subsystem: "sysntfy", category: "images")

    /// Decodes one icon after the other. iOS can use the same extension for several notifications at
    /// once, and the large pictures would together need too much memory.
    private actor IconDecoder {
        func decode(_ data: Data) throws -> CGImage {
            try ImageLoader.decode(data, limits: .notification)
        }
    }

    private static let iconDecoder = IconDecoder()

    private let store: Store
    /// Images that are loaded or being loaded, so that messages with the same icon share it.
    private var images: [URL: Task<CGImage?, Never>] = [:]

    /// - Parameter database: Path of the history database, which also holds the cache
    init(database: String) throws {
        store = try Store(path: database)
    }

    /// Get an image, or `nil` if it is unusable.
    public func image(at url: URL) async -> CGImage? {
        if let task = images[url] {
            return await task.value
        }
        let task = Task { await load(url) }
        images[url] = task
        return await task.value
    }

    /// Get a small image for a notification, or `nil` if that fails. This does not keep it.
    public static func icon(at url: URL) async -> CGImage? {
        do {
            return try await iconDecoder.decode(
                download(url, with: quickSession, limits: .notification))
        } catch {
            logger.warning("icon not shown: \(error.localizedDescription)")
            return nil
        }
    }

    /// Free the memory used by the images. They stay in the database.
    public func clear() {
        images = [:]
    }

    private func load(_ url: URL) async -> CGImage? {
        do {
            if let data = try store.image(url) {
                return try Self.decode(data)
            }
            let data = try await Self.download(url, with: Self.session, limits: .app)
            // Decode first, so that only usable images are cached.
            let image = try Self.decode(data)
            try store.saveImage(url, data, at: Int(Date.now.timeIntervalSince1970))
            return image
        } catch {
            Self.logger.warning("image not shown: \(error.localizedDescription)")
            if error is URLError {
                // The connection failed, so try again later. A missing or broken file stays so.
                images[url] = nil
            }
            return nil
        }
    }

    private static func download(
        _ url: URL, with session: URLSession, limits: Limits
    ) async throws -> Data {
        let (bytes, response) = try await session.bytes(from: url)
        try ServerError.check(response)
        var data = Data()
        for try await byte in bytes {
            guard data.count < limits.downloadBytes else { throw Failure.tooLarge }
            data.append(byte)
        }
        return data
    }

    /// Turn a downloaded file into a picture of a reasonable size.
    static func decode(_ data: Data, limits: Limits = .app) throws -> CGImage {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
            let details = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
            let width = details[kCGImagePropertyPixelWidth] as? Int,
            let height = details[kCGImagePropertyPixelHeight] as? Int
        else { throw Failure.unreadable }
        guard max(width, height) <= limits.side else { throw Failure.tooLarge }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            // Photos can be stored sideways, with a note that says which way is up.
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: min(max(width, height), limits.thumbnailSide),
        ]
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
        else { throw Failure.unreadable }
        return image
    }
}
