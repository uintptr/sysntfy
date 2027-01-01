import Foundation
import Testing

@testable import SysntfyCore

@Suite struct ConfigurationTests {
    @Test func inputIsCleanedUp() throws {
        let configuration = try configuration(
            server: " https://ntfy.example/ ", topics: "cron, builds cron", token: " ")

        #expect(configuration.server == "https://ntfy.example")
        #expect(configuration.topics == [Topic(name: "cron"), Topic(name: "builds")])
        #expect(configuration.token == nil)
    }

    @Test(arguments: ["", "ntfy.sh", "ftp://ntfy.sh", "https://", "https://a b"])
    func badServerIsRefused(server: String) {
        #expect(throws: ConfigurationError.invalidServer) { try configuration(server: server) }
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
        #expect(try configuration(server: typed).server == saved)
    }

    @Test func iPhoneOnlyAcceptsAndSuggestsEncryption() throws {
        var configuration = Configuration()
        for address in ["http://ntfy.example", "ntfy.example"] {
            #expect(throws: ConfigurationError.insecureServer) {
                try configuration.setServer(address, allowsHTTP: false)
            }
        }
        try configuration.setServer("https://ntfy.example", allowsHTTP: false)
        #expect(configuration.server == "https://ntfy.example")
    }

    @Test(arguments: [
        ("https://a.example/ntfy", "tk_secret"), ("http://a.example", "tk_secret"),
        ("https://b.example", ""), ("https://a.example.evil.example", ""),
    ])
    func tokenIsOnlyKeptForTheSameComputer(server: String, token: String) throws {
        var configuration = try configuration(server: "https://a.example", token: "tk_secret")

        try configuration.setServer(server)

        #expect(configuration.tokenText == token)
    }

    /// Older versions saved the address as it was typed.
    @Test func tokenIsKeptIfTheSavedAddressHasCapitalLetters() throws {
        let saved = #"{"server":"https://Ntfy.Example","token":"tk_secret","topics":[]}"#
        var configuration = try JSONDecoder().decode(Configuration.self, from: Data(saved.utf8))

        try configuration.setServer(configuration.server)

        #expect(configuration.server == "https://ntfy.example")
        #expect(configuration.tokenText == "tk_secret")
    }

    @Test(arguments: ["a/b", "café", String(repeating: "x", count: 65)])
    func badTopicIsRefusedAndNothingIsAdded(topic: String) {
        var configuration = Configuration()

        #expect(throws: ConfigurationError.invalidTopic(topic)) {
            try configuration.addTopics("cron \(topic)")
        }
        #expect(configuration.topics.isEmpty)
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
            configuration.topics[1].isEnabled = false
            configuration.topics[0].quietHours = quietHours(from: 1, to: 2, days: [3])

            try configuration.save(to: directory)
            try configuration.save(to: directory)

            #expect(try Configuration.load(from: directory) == configuration)
            #expect(configuration.ignores("b") && !configuration.ignores("a"))
            #expect(
                try FileManager.default.contentsOfDirectory(atPath: directory.path()).count == 1)
            let file = directory.appending(path: "config.json").path()
            let attributes = try FileManager.default.attributesOfItem(atPath: file)
            #expect(attributes[.posixPermissions] as? Int == 0o600)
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

            #expect(imported.server == "https://ntfy.example")
            let nights = quietHours(from: 22 * 60 + 30, to: 7 * 60 + 5, days: [1, 6])
            #expect(
                imported.topics == [
                    Topic(name: "cron", quietHours: QuietHours(days: [])),
                    Topic(name: "builds", isEnabled: false, quietHours: nights),
                ])
            #expect(imported.tokenText == "tk_secret")

            try Configuration().save(to: directory)
            #expect(try Configuration.load(from: directory) == Configuration())
        }
    }

    @Test func rustFileWithoutOptionalFieldsIsRead() throws {
        let configuration = try Configuration(rustFile: "topics = [\"cron\"]")

        #expect(configuration.server == "https://ntfy.sh")
        #expect(configuration.topics == [Topic(name: "cron")])
        #expect(configuration.token == nil)
    }
}
