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
}
