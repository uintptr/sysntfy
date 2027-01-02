import Foundation
import ImageIO
import Testing
import UniformTypeIdentifiers

@testable import SysntfyCore
@testable import SysntfyViews

@Suite struct TopicPictureTests {
    @Test(arguments: [
        (1000, 500, 480), (500, 2000, 480), (30, 20, 20), (480, 480, 480), (900, 1, 1),
    ])
    func pictureBecomesASquareThatIsNeverEnlarged(width: Int, height: Int, side: Int) throws {
        let picture = try ImageLoader.decode(topicPicture(from: png(width, height)))

        #expect(picture.width == side)
        #expect(picture.height == side)
    }

    /// Cameras store photos sideways, and say how to turn them.
    @Test func photoIsTurnedTheRightWay() throws {
        let context = try #require(
            CGContext(
                data: nil, width: 40, height: 40, bitsPerComponent: 8, bytesPerRow: 0,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: 0))
        context.setFillColor(gray: 1, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: 20, height: 40))
        let photo = NSMutableData()
        let file = try #require(
            CGImageDestinationCreateWithData(photo, UTType.jpeg.identifier as CFString, 1, nil))
        // The left side of what is stored is the top of the photo.
        let details = [kCGImagePropertyOrientation: 6] as CFDictionary
        CGImageDestinationAddImage(file, try #require(context.makeImage()), details)
        try #require(CGImageDestinationFinalize(file))

        let picture = try ImageLoader.decode(topicPicture(from: photo as Data))

        // Draw it with one byte per pixel, from the top left.
        var pixels = [UInt8](repeating: 0, count: 40 * 40)
        pixels.withUnsafeMutableBytes { bytes in
            CGContext(
                data: bytes.baseAddress, width: 40, height: 40, bitsPerComponent: 8,
                bytesPerRow: 40, space: CGColorSpaceCreateDeviceGray(), bitmapInfo: 0
            )?.draw(picture, in: CGRect(x: 0, y: 0, width: 40, height: 40))
        }
        #expect(pixels[5 * 40 + 35] > 200)
        #expect(pixels[35 * 40 + 5] < 50)
    }

    @Test func otherFilesAreRefused() {
        #expect(throws: PictureError.unreadable) { try topicPicture(from: Data("text".utf8)) }
        #expect(throws: PictureError.unreadable) { try topicPicture(from: Data()) }
    }
}

@MainActor
@Suite(.timeLimit(.minutes(1))) struct TopicIconsTests {
    private static let list = """
        [{"topic":"cron","url":"https://example.com/icons/cron.png?v=1"},
        {"topic":"odd","url":"file:///etc/passwd"}]
        """

    /// A server that gives every request the same reply.
    ///
    /// - Parameter listDelay: Seconds before the reply to a request for the list
    private func serve(
        _ body: String, status: String = "200 OK", listDelay: TimeInterval = 0
    ) async throws -> LocalServer {
        try await LocalServer(
            reply: """
                HTTP/1.1 \(status)\r
                Connection: close\r
                Content-Length: \(body.utf8.count)\r
                \r
                \(body)
                """, delay: listDelay, delayed: "GET")
    }

    private func session(_ directory: URL, _ address: String) throws -> Session {
        let session = try Session(directory: directory, isPaused: true)
        try session.save(configuration(server: address, token: "tk_test"))
        return session
    }

    private let cron = TopicID(server: Configuration().first.id, name: "cron")

    @Test func picturesAreListedAndKeptForTheNextTime() async throws {
        try await withDirectory { directory in
            let server = try await serve(Self.list)
            let first = try session(directory, server.address)
            #expect(first.topicIcons.isEmpty)

            await first.updateTopicIcons()

            // Only addresses of web pages are used.
            let icons = ["cron": URL(string: "https://example.com/icons/cron.png?v=1")]
            #expect(first.topicIcons[server.address] == icons)
            let requests = await server.stop()
            #expect(requests.count == 1)
            #expect(requests[0].hasPrefix("GET /v1/icons HTTP"))
            #expect(requests[0].contains("Bearer tk_test"))

            // Nothing answers anymore.
            let second = try Session(directory: directory, isPaused: true)
            await second.updateTopicIcons()
            #expect(second.topicIcons[server.address] == icons)
        }
    }

    @Test func onlyAnAnswerThatThereAreNoPicturesRemovesThem() async throws {
        try await withDirectory { directory in
            let store = try Store(path: directory.appending(path: "history.db").path())
            for (status, body, isKept) in [
                ("200 OK", "<html>", true), ("502 Bad Gateway", "", true),
                ("404 Not Found", "", false),
            ] {
                let server = try await serve(body, status: status)
                try store.saveTopicIcons(
                    [TopicIcon(topic: "cron", url: "https://example.com/a")], from: server.address)
                let session = try session(directory, server.address)

                await session.updateTopicIcons()

                #expect((session.topicIcons[server.address] != nil) == isKept)
                #expect(try (store.topicIcons()[server.address] != nil) == isKept)
            }
        }
    }

    @Test func serversWithoutTopicsAreNotAsked() async throws {
        try await withDirectory { directory in
            let server = try await serve(Self.list)
            let session = try session(directory, server.address)
            let sources = session.topicIconSources
            var configuration = session.configuration
            configuration.first.topics[0].quietHours.isEnabled = true
            try session.save(configuration)
            // Nothing that matters for the pictures has changed.
            #expect(session.topicIconSources == sources)

            configuration.first.topics = []
            try session.save(configuration)
            await session.updateTopicIcons()

            #expect(await server.stop().isEmpty)
        }
    }

    @Test func pictureIsSetAndRemoved() async throws {
        try await withDirectory { directory in
            let server = try await serve(
                #"{"topic":"cron","url":"https://example.com/icons/cron.png?v=2"}"#)
            let store = try Store(path: directory.appending(path: "history.db").path())
            let other = TopicIcon(topic: "other", url: "https://example.com/other")
            try store.saveTopicIcons(
                [other, TopicIcon(topic: "cron", url: "https://example.com/old")],
                from: server.address)
            let session = try session(directory, server.address)

            try await session.setIcon(of: cron, to: png(20, 10))
            let icons = try #require(session.topicIcons[server.address])
            #expect(
                icons.mapValues(\.absoluteString) == [
                    "cron": "https://example.com/icons/cron.png?v=2", "other": other.url,
                ])

            try await session.deleteIcon(of: cron)
            #expect(session.topicIcons[server.address]?.keys.sorted() == ["other"])
            #expect(try store.topicIcons()[server.address] == [other])

            let requests = await server.stop()
            #expect(requests.count == 2)
            #expect(requests[0].hasPrefix("PUT /v1/icons/cron HTTP"))
            #expect(requests[0].contains("PNG"))
            #expect(requests[1].hasPrefix("DELETE /v1/icons/cron HTTP"))
            #expect(requests.allSatisfy { $0.contains("Bearer tk_test") })
        }
    }

    @Test func listFromBeforeAChangeIsIgnored() async throws {
        try await withDirectory { directory in
            let server = try await serve(Self.list, listDelay: 0.3)
            let session = try session(directory, server.address)

            async let update: Void = session.updateTopicIcons()
            _ = try await server.requests.first(1)
            try await session.deleteIcon(of: cron)
            await update

            #expect(session.topicIcons[server.address] == [:])
        }
    }

    /// iOS stops the app in the background once nothing is left to wait for.
    @Test func changeIsWaitedFor() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: accepted, delay: 0.2)
            let session = try session(directory, server.address)

            async let change: Void = session.deleteIcon(of: cron)
            _ = try await server.requests.first(1)
            await session.finish()

            #expect(session.topicIcons[server.address] == [:])
            try await change
        }
    }

    @Test func settingsSayWhyAPictureWasRefused() async throws {
        try await withDirectory { directory in
            let server = try await serve("", status: "403 Forbidden")
            let session = try session(directory, server.address)
            let form = SettingsForm(session: session).servers[0]
            #expect(!form.hasTopicIcons)

            await form.changeIcon(of: cron) { Data("text".utf8) }
            #expect(form.topicError == PictureError.unreadable.localizedDescription)
            await form.changeIcon(of: cron) { try png(20, 20) }
            #expect(form.topicError == ServerError.denied.localizedDescription)
            await form.changeIcon(of: cron, to: nil)
            #expect(form.topicError == ServerError.denied.localizedDescription)

            // The file that is not a picture was never sent.
            #expect(await server.stop().count == 2)
            #expect(session.topicIcons.isEmpty)
        }
    }
}
