import Foundation
import Testing

@testable import SysntfyCore

private func parse(_ line: String) throws -> StreamLine {
    try JSONDecoder().decode(StreamLine.self, from: Data(line.utf8))
}

/// A title, tags, the emoji to show as a picture, and the title without it. With so many, the
/// compiler takes too long to find out the type by itself.
private let headings: [(title: String?, tags: [String], emoji: String?, expected: String)] = [
    ("\u{1F916} Backup", [], "\u{1F916}", "Backup"),
    ("\u{1F916}Backup", [], "\u{1F916}", "Backup"),
    ("Backup", ["tada", "nas"], "\u{1F389}", "Backup"),
    ("Backup \u{1F389}", [], nil, "Backup \u{1F389}"),
    ("Both", ["warning", "tada"], "\u{26A0}\u{FE0F}", "\u{1F389} Both"),
    ("3 files, \u{A9} 2026", [], nil, "3 files, \u{A9} 2026"),
    ("\u{1F916}", [], "\u{1F916}", "cron"),
    (nil, ["tada"], "\u{1F389}", "cron"),
    (nil, [], nil, "cron"),
    // A shrugging man, without the U+FE0F that should be at the end.
    ("\u{1F937}\u{200D}\u{2642} Host", [], "\u{1F937}\u{200D}\u{2642}", "Host"),
    // A lightning bolt has color by itself, so U+FE0F changes nothing.
    ("\u{26A1}\u{FE0F}", [], "\u{26A1}\u{FE0F}", "cron"),
    // Signs that are only emoji because of U+FE0F, or because of the color of the skin.
    ("\u{A9}\u{FE0F} 2026", [], "\u{A9}\u{FE0F}", "2026"),
    ("\u{261D}\u{1F3FD} Up", [], "\u{261D}\u{1F3FD}", "Up"),
]

@Suite struct MessageTests {
    @Test func minimalMessageGetsDefaults() throws {
        let line = #"{"id":"a","time":5,"expires":9,"event":"message","topic":"cron"}"#

        #expect(try parse(line) == .message(Message(id: "a", time: 5, topic: "cron")))
    }

    @Test func everyKindOfActionIsParsedAndSurvivesStorage() throws {
        let line = #"""
            {"id":"a","sequence_id":"s","time":5,"event":"message","topic":"t","actions":[
            {"id":"1","action":"view","label":"Open","url":"https://x","clear":true},
            {"id":"2","action":"http","label":"Yes","url":"https://y","body":"yes:1"},
            {"id":"3","action":"copy","label":"Copy","value":"42"},
            {"id":"4","action":"broadcast","label":"Snap","extras":{"a":"b"}}]}
            """#

        guard case .message(let message) = try parse(line) else {
            Issue.record("expected a message")
            return
        }

        #expect(
            message.actions == [
                .view(label: "Open", url: "https://x"),
                .http(HTTPAction(label: "Yes", url: "https://y", method: "POST", body: "yes:1")),
                .copy(label: "Copy", value: "42"),
                .unsupported,
            ])
        #expect(message.sequence == "s")
        let stored = try JSONEncoder().encode(message)
        #expect(try JSONDecoder().decode(Message.self, from: stored) == message)
    }

    @Test(arguments: [
        ("open", StreamLine.open), ("keepalive", .keepalive), ("poll_request", .other),
    ])
    func controlEventsAreParsed(name: String, expected: StreamLine) throws {
        #expect(try parse(#"{"id":"a","time":5,"event":"\#(name)","topic":"t"}"#) == expected)
    }

    @Test func deletionIsParsed() throws {
        let line = #"{"id":"d","sequence_id":"a","time":5,"event":"message_delete","topic":"t"}"#

        let deletion = Message(id: "d", sequenceID: "a", time: 5, topic: "t")
        #expect(try parse(line) == .deletion(deletion))
        #expect(
            try parse(line.replacing("message_delete", with: "message_clear"))
                == .reading(deletion))
    }

    @Test(arguments: headings)
    func headingShowsTheFirstEmojiAsPicture(
        title: String?, tags: [String], emoji: String?, expected: String
    ) {
        var message = sample("a")
        message.title = title
        message.tags = tags

        #expect(message.heading.emoji == emoji)
        #expect(message.heading.title == expected)
    }

    @Test(arguments: [
        ("https://a.example", "Backup", ["x"], nil, "\u{274C} Backup"),
        ("https://a.example", "\u{1F916} Backup", [], nil, "\u{1F916} Backup"),
        ("https://a.example", nil, ["x"], nil, "\u{274C}"),
        ("https://a.example", nil, [], nil, "cron"),
        // This icon is never shown.
        ("file:///a", "Backup", ["x"], "\u{274C}", "Backup"),
    ])
    func headingKeepsTheEmojiIfAnIconTakesItsPlace(
        icon: String, title: String?, tags: [String], emoji: String?, expected: String
    ) {
        var message = sample("a")
        message.icon = icon
        message.title = title
        message.tags = tags

        #expect(message.heading.emoji == emoji)
        #expect(message.heading.title == expected)
    }

    @Test func emojiAreSeparateFromLabels() {
        var message = sample("a")
        message.tags = ["warning", "backup", "tada"]

        #expect(message.emoji == "\u{26A0}\u{FE0F}\u{1F389}")
        #expect(message.labels == ["backup"])
    }

    @Test func buttonsLeaveOutWhatIsUnsafeOrUnsupported() throws {
        var message = sample("a")
        message.click = "https://a.example"
        message.attachment = Attachment(name: "log.txt", url: "file:///etc/passwd")
        message.actions = [
            .view(label: "View", url: "javascript:alert(1)"),
            .view(label: "View", url: "https://b.example"),
            .unsupported,
            .http(HTTPAction(label: "Yes", url: "ftp://c.example")),
            .http(HTTPAction(label: "Yes", url: "https://d.example")),
            .copy(label: "Code", value: "42"),
        ]

        #expect(
            message.buttons == [
                .open(label: "Open Link", url: try #require(URL(string: "https://a.example"))),
                .open(label: "View", url: try #require(URL(string: "https://b.example"))),
                .send(label: "Yes", index: 4),
                .copy(label: "Code", text: "42"),
            ])
        #expect(message.request(at: 3) == nil)
        #expect(message.request(at: 6) == nil)
    }

    @Test(arguments: [
        ("https://a.example", "image/png", true, true),
        ("https://a.example", "text/plain", false, true),
        ("https://a.example", nil, false, true),
        ("file:///a", "image/png", false, false),
    ])
    func picturesAreImagesFromTheWeb(
        url: String, type: String?, isPicture: Bool, isIcon: Bool
    ) {
        var message = sample("a")
        message.attachment = Attachment(name: "file", url: url, type: type)
        message.icon = url

        #expect((message.pictureURL != nil) == isPicture)
        #expect((message.iconURL != nil) == isIcon)
    }

    @Test func linksCanAlsoOpenEmailsWhereThatIsAllowed() {
        let schemes: Set = ["message", "googlegmail"]
        for text in ["message://%3Cabc.1@mail.example%3E", "googlegmail:///cv=1/2"] {
            #expect(linkURL(text, mailSchemes: schemes)?.absoluteString == text)
            #expect(linkURL(text) == nil)
        }
        #expect(linkURL("https://example.com", mailSchemes: schemes) != nil)
        #expect(linkURL("file:///etc/passwd", mailSchemes: schemes) == nil)
    }

    @Test func onlyWebAddressesAreAllowed() {
        for text in ["https://example.com", "HTTP://example.com"] {
            #expect(webURL(text) != nil)
        }
        for text in ["file:///etc/passwd", "javascript:alert(1)", "http:/x", "éééé", ""] {
            #expect(webURL(text) == nil, "\(text)")
        }
    }

    @Test(arguments: [
        (-5, "now"), (59, "now"), (60, "1m"), (3599, "59m"), (3600, "1h"), (86_400, "1d"),
    ])
    func ageChangesUnitAtItsBoundary(seconds: Int, expected: String) {
        #expect(formatAge(seconds: seconds) == expected)
    }
}
