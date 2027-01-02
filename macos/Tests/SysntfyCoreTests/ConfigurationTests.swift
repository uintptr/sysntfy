import Foundation
import Testing

@testable import SysntfyCore

@Suite struct ConfigurationTests {
    @Test func inputIsCleanedUp() throws {
        let server = try server(
            " https://ntfy.example/ ", topics: "cron, builds cron", token: " ")

        #expect(server.address == "https://ntfy.example")
        #expect(server.topics == [Topic(name: "cron"), Topic(name: "builds")])
        #expect(server.token == nil)
    }

    @Test(arguments: ["", "ntfy.sh", "ftp://ntfy.sh", "https://", "https://a b"])
    func badServerIsRefused(address: String) {
        #expect(throws: ConfigurationError.invalidServer) { try server(address) }
    }

    /// The iPhone recognizes notifications by a hash of the address.
    @Test(arguments: [
        ("HTTPS://Ntfy.Example/", "https://ntfy.example"),
        ("https://ntfy.example:443", "https://ntfy.example"),
        ("http://ntfy.example:80/Path", "http://ntfy.example/Path"),
        ("http://10.0.0.1:8080", "http://10.0.0.1:8080"),
        ("https://[fe80::1]:443", "https://[fe80::1]"),
    ])
    func addressIsAlwaysWrittenTheSameWay(typed: String, saved: String) throws {
        #expect(try server(typed).address == saved)
    }

    @Test func iPhoneOnlyAcceptsAndSuggestsEncryption() throws {
        var server = Server()
        for address in ["http://ntfy.example", "ntfy.example"] {
            #expect(throws: ConfigurationError.insecureServer) {
                try server.setAddress(address, allowsHTTP: false)
            }
        }
        try server.setAddress("https://ntfy.example", allowsHTTP: false)
        #expect(server.address == "https://ntfy.example")
    }

    @Test(arguments: [
        ("https://a.example/ntfy", "tk_secret"), ("http://a.example", "tk_secret"),
        ("https://b.example", ""), ("https://a.example.evil.example", ""),
    ])
    func tokenIsOnlyKeptForTheSameComputer(address: String, token: String) throws {
        var server = try server("https://a.example", token: "tk_secret")

        try server.setAddress(address)

        #expect(server.tokenText == token)
    }

    /// Older versions saved the address as it was typed.
    @Test func tokenIsKeptIfTheSavedAddressHasCapitalLetters() throws {
        let saved = #"{"id":"","address":"https://Ntfy.Example","token":"tk_secret","topics":[]}"#
        var server = try JSONDecoder().decode(Server.self, from: Data(saved.utf8))

        try server.setAddress(server.address)

        #expect(server.address == "https://ntfy.example")
        #expect(server.tokenText == "tk_secret")
    }

    @Test(arguments: ["a/b", "café", String(repeating: "x", count: 65)])
    func badTopicIsRefusedAndNothingIsAdded(topic: String) {
        var server = Server()

        #expect(throws: ConfigurationError.invalidTopic(topic)) {
            try server.addTopics("cron \(topic)")
        }
        #expect(server.topics.isEmpty)
    }

    @Test func printingHidesTheToken() throws {
        let configuration = try configuration(server: "https://ntfy.sh", token: "tk_secret")

        #expect(!"\(configuration)".contains("tk_secret"))
        #expect(!String(reflecting: configuration).contains("tk_secret"))
    }

    @Test func savedFileIsPrivateAndKeepsEveryField() async throws {
        try await withDirectory { directory in
            #expect(try Configuration.load(from: directory) == Configuration())
            var configuration = try configuration(
                server: "https://ntfy.example", topics: "a b", token: "tk_secret")
            configuration.first.topics[1].isEnabled = false
            configuration.first.topics[0].quietHours = quietHours(from: 1, to: 2, days: [3])

            try configuration.save(to: directory)
            try configuration.save(to: directory)

            #expect(try Configuration.load(from: directory) == configuration)
            #expect(configuration.first.ignores("b") && !configuration.first.ignores("a"))
            #expect(
                try FileManager.default.contentsOfDirectory(atPath: directory.path()).count == 1)
            let file = directory.appending(path: "config.json").path()
            let attributes = try FileManager.default.attributesOfItem(atPath: file)
            #expect(attributes[.posixPermissions] as? Int == 0o600)
        }
    }

    /// The Linux app has the same test with the same file, so that they can share one.
    @Test func fileIsWrittenLikeTheLinuxAppWritesIt() async throws {
        let tests = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        let shared = try Data(contentsOf: tests.appending(path: "config.json"))
        try await withDirectory { directory in
            let file = directory.appending(path: "config.json")
            try shared.write(to: file)

            let configuration = try Configuration.load(from: directory)
            try configuration.save(to: directory)

            let hours = quietHours(from: 22 * 60 + 30, to: 7 * 60 + 5, days: [1, 3, 5, 7])
            #expect(
                configuration.first.topics == [
                    Topic(name: "cron", quietHours: hours), Topic(name: "builds", isEnabled: false),
                ])
            #expect(
                String(decoding: try Data(contentsOf: file), as: UTF8.self)
                    == String(decoding: shared, as: UTF8.self))
        }
    }

    /// The file can be in a repository, with a link to it.
    @Test func linkStaysALink() async throws {
        try await withDirectory { directory in
            let (app, repository) = (
                directory.appending(path: "app"), directory.appending(path: "repository")
            )
            for directory in [app, repository] {
                try FileManager.default.createDirectory(
                    at: directory, withIntermediateDirectories: true)
            }
            try Configuration().save(to: repository)
            let link = app.appending(path: "config.json").path()
            try FileManager.default.createSymbolicLink(
                atPath: link, withDestinationPath: "../repository/config.json")
            let configuration = try configuration(server: "https://a.example", topics: "b")

            try configuration.save(to: app)

            #expect(
                try FileManager.default.destinationOfSymbolicLink(atPath: link)
                    == "../repository/config.json")
            #expect(try Configuration.load(from: repository) == configuration)
        }
    }

    @Test func fileFromBeforeThereWereQuietHoursIsRead() async throws {
        try await withDirectory { directory in
            let old = #"{"server":"https://a.example","topics":[{"name":"b","isEnabled":true}]}"#
            try Data(old.utf8).write(to: directory.appending(path: "config.json"))

            let expected = try configuration(server: "https://a.example", topics: "b")
            #expect(try Configuration.load(from: directory) == expected)
        }
    }

    @Test func fileWithOneServerIsReadAndReplaced() async throws {
        try await withDirectory { directory in
            let hours = #"{"isEnabled":true,"start":1,"end":2,"days":[3]}"#
            let old = """
                {"server":"https://a.example","token":"tk_secret",
                "topics":[{"name":"b","isEnabled":false,"quietHours":\(hours)}]}
                """
            try Data(old.utf8).write(to: directory.appending(path: "config.json"))

            var settings = try Configuration.load(from: directory)
            #expect(settings.servers.map(\.address) == ["https://a.example"])
            // The messages in the history belong to it.
            #expect(settings.first.id == "")
            #expect(settings.first.tokenText == "tk_secret")
            let nights = quietHours(from: 1, to: 2, days: [3])
            #expect(
                settings.first.topics == [Topic(name: "b", isEnabled: false, quietHours: nights)])

            _ = try settings.add("https://b.example", topics: "b", token: "tk_other")
            try settings.save(to: directory)
            #expect(try Configuration.load(from: directory) == settings)
        }
    }

    @Test func brokenFileIsReportedInsteadOfReplaced() async throws {
        try await withDirectory { directory in
            for text in ["{", "{}", #"{"servers":[{"id":""}]}"#] {
                try Data(text.utf8).write(to: directory.appending(path: "config.json"))
                #expect(throws: (any Error).self) { try Configuration.load(from: directory) }
            }
        }
    }

    @Test func serverIsOnlyThereOnceAndOneAlwaysStays() throws {
        var settings = try configuration(server: "https://a.example")
        let id = try settings.add("https://b.example")
        #expect(throws: ConfigurationError.knownServer) { try settings.add("https://A.example/") }
        var server = try #require(settings.server(id))
        try server.setAddress("https://a.example")
        #expect(throws: ConfigurationError.knownServer) { try settings.update(server) }
        #expect(settings.servers.map(\.address) == ["https://a.example", "https://b.example"])

        try server.setAddress("https://c.example")
        try settings.update(server)
        #expect(settings.servers.map(\.id) == ["", id])
        settings.remove("")
        #expect(settings.servers.map(\.address) == ["https://c.example"])
        settings.remove(id)
        #expect(settings.servers.count == 1)
    }

    @Test func topicsAreToldApartByTheirServerOnlyIfNeeded() throws {
        var settings = try configuration(server: "https://a.example:8080/x", topics: "cron mail")
        let other = try settings.add("https://b.example", topics: "cron")
        func label(_ name: String, on server: Server.ID) -> String {
            settings.label(of: TopicID(server: server, name: name))
        }

        #expect(label("cron", on: "") == "cron (a.example:8080/x)")
        #expect(label("cron", on: other) == "cron (b.example)")
        #expect(label("mail", on: "") == "mail")
        #expect(label("cron", on: "gone") == "cron")
    }

    @Test func settingsOfTheRustAppAreUsedUntilThereAreNewOnes() async throws {
        try await withDirectory { directory in
            let old = """
                server = "https://ntfy.example"
                topics = [
                    "cron",
                    "builds",
                ]
                ignored = ["builds"]
                token = "tk_secret"

                [quiet_hours.builds]
                enabled = true
                start = "22:30:00"
                end = "07:05:00"
                days = [
                    true,
                    false,
                    false,
                    false,
                    false,
                    true,
                    false,
                ]

                [quiet_hours.cron]
                enabled = false
                start = "18:00:00"
                end = "09:00:00"
                days = [
                    false,
                    false,
                    false,
                    false,
                    false,
                    false,
                    false,
                ]
                """
            try Data(old.utf8).write(to: directory.appending(path: "config.toml"))

            let imported = try Configuration.load(from: directory)

            #expect(imported.first.address == "https://ntfy.example")
            let nights = quietHours(from: 22 * 60 + 30, to: 7 * 60 + 5, days: [1, 6])
            #expect(
                imported.first.topics == [
                    Topic(name: "cron", quietHours: QuietHours(days: [])),
                    Topic(name: "builds", isEnabled: false, quietHours: nights),
                ])
            #expect(imported.first.tokenText == "tk_secret")

            try Configuration().save(to: directory)
            #expect(try Configuration.load(from: directory) == Configuration())
        }
    }

    /// Half of it could be understood, but then the token would go to the wrong server.
    @Test func newFileOfTheRustAppIsNotUsed() async throws {
        try await withDirectory { directory in
            let new = """
                [[servers]]
                id = ""
                address = "https://ntfy.example"
                topics = ["cron"]
                token = "tk_secret"
                """
            try Data(new.utf8).write(to: directory.appending(path: "config.toml"))

            #expect(try Configuration.load(from: directory) == Configuration())
        }
    }

    @Test func rustFileWithoutOptionalFieldsIsRead() throws {
        let configuration = try Configuration(rustFile: "topics = [\"cron\"]")

        #expect(configuration.first.address == "https://ntfy.sh")
        #expect(configuration.first.topics == [Topic(name: "cron")])
        #expect(configuration.first.token == nil)
    }
}
