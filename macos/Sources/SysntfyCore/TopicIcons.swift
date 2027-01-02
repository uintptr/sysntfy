import Foundation
import ImageIO
import UniformTypeIdentifiers

// The pictures of topics, which only our own server has.

/// The picture of a topic, as the server describes it.
struct TopicIcon: Equatable, Sendable, Codable {
    let topic: String
    /// Address of the picture. It changes whenever the picture does.
    let url: String
}

/// Why a file cannot become the picture of a topic.
enum PictureError: LocalizedError {
    case unreadable

    var errorDescription: String? { "This file is not a picture that can be used." }
}

extension Server {
    /// - Parameter topic: The topic to change, or `nil` for the list
    private func iconRequest(_ method: String = "GET", topic: String? = nil) throws -> URLRequest {
        guard var url = URL(string: address) else { throw URLError(.badURL) }
        url.append(components: "v1", "icons")
        if let topic {
            url.append(component: topic)
        }
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.authorize(with: token)
        return request
    }

    /// Get the list of all topics that have a picture.
    ///
    /// - Returns: The list, or `nil` if this server has no pictures of topics
    func topicIcons() async throws -> [TopicIcon]? {
        do {
            return try JSONDecoder().decode([TopicIcon].self, from: await iconRequest().send())
        } catch ServerError.status(404) {
            return nil
        }
    }

    /// Set the picture of a topic for everyone.
    ///
    /// - Parameters:
    ///   - topic: Name of the topic
    ///   - picture: A file from ``topicPicture(from:)``
    func setIcon(of topic: String, to picture: Data) async throws -> TopicIcon {
        var request = try iconRequest("PUT", topic: topic)
        request.httpBody = picture
        return try JSONDecoder().decode(TopicIcon.self, from: await request.send())
    }

    /// Delete the picture of a topic for everyone, if it still has one.
    func deleteIcon(of topic: String) async throws {
        do {
            try await iconRequest("DELETE", topic: topic).send()
        } catch ServerError.status(404) {}
    }
}

/// Longest side of a new picture. With one byte for each color, a picture of this size is smaller than
/// the 1 MB that the server accepts, even if it cannot be compressed.
private let pictureSide = 480

/// Turn any picture, such as a photo, into one that the server accepts: a square PNG file.
///
/// It gets the middle of the picture, and is never enlarged.
func topicPicture(from file: Data) throws -> Data {
    guard let source = CGImageSourceCreateWithData(file as CFData, nil),
        let details = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
        let width = details[kCGImagePropertyPixelWidth] as? Int,
        let height = details[kCGImagePropertyPixelHeight] as? Int, min(width, height) > 0
    else { throw PictureError.unreadable }
    let side = min(pictureSide, width, height)
    let longest = (Double(max(width, height) * side) / Double(min(width, height))).rounded(.up)
    let options: [CFString: Any] = [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        // Photos can be stored sideways, with a note that says which way is up.
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceThumbnailMaxPixelSize: longest,
    ]
    let data = NSMutableData()
    guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
        let space = CGColorSpace(name: CGColorSpace.sRGB),
        let square = CGContext(
            data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 0, space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
        let png = CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil)
    else { throw PictureError.unreadable }
    // What is outside of the square is cut off.
    square.draw(
        image,
        in: CGRect(
            x: (side - image.width) / 2, y: (side - image.height) / 2, width: image.width,
            height: image.height))
    guard let picture = square.makeImage() else { throw PictureError.unreadable }
    CGImageDestinationAddImage(png, picture, nil)
    guard CGImageDestinationFinalize(png) else { throw PictureError.unreadable }
    return data as Data
}
