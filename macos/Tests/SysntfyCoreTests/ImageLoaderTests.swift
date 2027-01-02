import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers

@testable import SysntfyCore

/// A black picture as a PNG file.
private func png(_ width: Int, _ height: Int) throws -> Data {
    let context = try #require(
        CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceGray(), bitmapInfo: 0))
    let image = try #require(context.makeImage())
    let data = NSMutableData()
    let file = try #require(
        CGImageDestinationCreateWithData(data, UTType.png.identifier as CFString, 1, nil))
    CGImageDestinationAddImage(file, image, nil)
    try #require(CGImageDestinationFinalize(file))
    return data as Data
}

@Suite(.timeLimit(.minutes(1))) struct ImageLoaderTests {
    @Test(arguments: [(20, 10, 20, 10), (1600, 400, 800, 200)])
    func onlyLargeImagesShrink(width: Int, height: Int, newWidth: Int, newHeight: Int) throws {
        let image = try ImageLoader.decode(png(width, height))

        #expect(image.width == newWidth)
        #expect(image.height == newHeight)
    }

    @Test func oversizedAndInvalidImagesAreRefused() throws {
        let tooWide = try png(10_001, 1)

        #expect(throws: ImageLoader.Failure.tooLarge) { try ImageLoader.decode(tooWide) }
        #expect(throws: ImageLoader.Failure.unreadable) {
            try ImageLoader.decode(Data("<html>not an image</html>".utf8))
        }
    }

    @Test func imagesComeFromTheCacheAndBadOnesAreLeftOut() async throws {
        try await withDirectory { directory in
            let database = directory.appending(path: "history.db").path()
            // Nothing answers at these addresses, so an image can only come from the cache.
            let good = try #require(URL(string: "http://127.0.0.1:1/good"))
            let bad = try #require(URL(string: "http://127.0.0.1:1/bad"))
            let store = try Store(path: database)
            try store.saveImage(good, png(20, 10), at: 1)
            try store.saveImage(bad, Data("junk".utf8), at: 1)
            let loader = try ImageLoader(database: database)

            #expect(await loader.image(at: good)?.width == 20)
            #expect(await loader.image(at: bad) == nil)
        }
    }

    @Test func lostConnectionIsNotHeldAgainstAnImage() async throws {
        try await withDirectory { directory in
            let loader = try ImageLoader(database: directory.appending(path: "history.db").path())
            // The server hangs up in the middle of the file.
            let server = try await LocalServer(
                reply: "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nhalf")
            let missing = try await LocalServer(
                reply: "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")

            for path in ["a", "b"] {
                for server in [server, missing] {
                    let image = try #require(URL(string: "\(server.address)/image"))
                    #expect(await loader.image(at: image) == nil)
                    // Marks the end of this round in the requests.
                    let mark = try #require(URL(string: "\(server.address)/\(path)"))
                    _ = try? await URLSession.ephemeral(silence: 5).data(from: mark)
                }
            }

            let paths = { (request: String) in String(request.split(separator: " ")[1]) }
            let retried = try await server.requests.first(4).map(paths)
            #expect(retried == ["/image", "/a", "/image", "/b"])
            let remembered = try await missing.requests.first(3).map(paths)
            #expect(remembered == ["/image", "/a", "/b"])
        }
    }

    @Test func downloadedImageIsCached() async throws {
        try await withDirectory { directory in
            let database = directory.appending(path: "history.db").path()
            let picture = try png(20, 10)
            let server = try await LocalServer(
                reply: "HTTP/1.1 200 OK\r\nContent-Length: \(picture.count)\r\n\r\n",
                body: picture)
            let url = try #require(URL(string: "\(server.address)/icon"))
            let loader = try ImageLoader(database: database)

            let image = await loader.image(at: url)

            #expect(image?.width == 20)
            #expect(try Store(path: database).image(url) == picture)
            #expect(try await server.requests.first(1)[0].hasPrefix("GET /icon "))
        }
    }

    @Test(arguments: [(400, 200, 180), (1025, 1, nil)])
    func notificationsOnlyGetSmallIcons(width: Int, height: Int, newWidth: Int?) async throws {
        let picture = try png(width, height)
        let server = try await LocalServer(
            reply: "HTTP/1.1 200 OK\r\nContent-Length: \(picture.count)\r\n\r\n", body: picture)
        let url = try #require(URL(string: "\(server.address)/icon"))

        #expect(await ImageLoader.icon(at: url)?.width == newWidth)
    }
}
