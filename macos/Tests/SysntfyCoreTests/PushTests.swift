import Foundation
import Testing

@testable import SysntfyCore

// Made with `shasum -a 256`, because the server makes the same ones.
private let mailHash = "d4439863cf08bb68803608dc9898b5adac913f0602ba32b1eb56f72f67c37462"
private let firstID = "90aed47f754235682c8815545440d51f89231d2ce00a98f4d3c27add96fdf0e9"
private let sequenceID = "8180148e645689264e950a9bd043e70b7347c00964699f6e487e9ce0aa8c92a1"

private let deviceToken = Data([0x00, 0xab, 0xff])

private func reply(_ status: String, _ body: String = "") -> String {
    "HTTP/1.1 \(status)\r\nConnection: close\r\nContent-Length: \(body.utf8.count)\r\n\r\n\(body)"
}

@Suite(.timeLimit(.minutes(1))) struct PushTests {
    private func payload(server: String) throws -> PushPayload {
        // The hash depends on the port of the local server, so let the app calculate it.
        let hash = Message(id: "mail", time: 0, topic: server).notificationID
        return PushPayload(["ntfy": ["topic": hash, "message_id": "m1"]])
    }

    @Test func updatesShareTheIdentifierOfTheNotification() {
        var message = Message(id: "m1", time: 0, topic: "mail")
        #expect(message.notificationID == firstID)

        message.sequenceID = "seq1"
        #expect(message.notificationID == sequenceID)
    }

    @Test func topicIsRecognizedByItsHash() throws {
        let configuration = try configuration(server: "https://ntfy.example", topics: "cron mail")

        let payload = PushPayload(["ntfy": ["topic": mailHash]])

        #expect(configuration.topic(of: payload)?.name == "mail")
        // Another server can have such a topic too.
        var several = try SysntfyCoreTests.configuration(
            server: "https://a.example", topics: "mail")
        let id = try several.add("https://ntfy.example", topics: "mail")
        #expect(several.source(mailHash)?.server.id == id)
        #expect(configuration.topic(of: PushPayload(["ntfy": ["topic": firstID]])) == nil)
    }

    /// Quiet from 18:00 to 9:00, here at 18:00 and at 9:00.
    @Test(arguments: [
        ("active", 18, true), ("passive", 18, true), ("time-sensitive", 18, false),
        ("active", 9, false),
    ])
    func quietHoursSilenceAllButUrgentNotifications(level: String, hour: Int, isQuiet: Bool)
        throws
    {
        var configuration = try configuration(server: "https://ntfy.example", topics: "mail cron")
        configuration.first.topics[0].quietHours = quietHours(days: [])
        let now = try #require(Calendar.current.date(minutesAfterMidnight: hour * 60, on: .now))
        func payload(_ topic: String) -> PushPayload {
            let hash = Message(id: topic, time: 0, topic: "https://ntfy.example").notificationID
            return PushPayload(["aps": ["interruption-level": level], "ntfy": ["topic": hash]])
        }

        let silence = Silence(configuration)
        #expect(silence.isQuiet(payload("mail"), at: now) == isQuiet)
        // The topics of another server have quiet hours of their own.
        _ = try configuration.add("https://b.example", topics: "mail")
        #expect(Silence(configuration).isQuiet(payload("mail"), at: now) == isQuiet)
        #expect(!silence.isQuiet(payload("cron"), at: now))
        #expect(!silence.isQuiet(PushPayload([:]), at: now))
    }

    /// This file is not encrypted, so that it can be read before the phone is unlocked.
    @Test func quietHoursAreAlsoSavedWithoutAnythingSecret() async throws {
        var configuration = try configuration(
            server: "https://ntfy.example", topics: "mail", token: "tk_test")
        configuration.first.topics[0].quietHours = quietHours()
        let silence = Silence(configuration)

        try await withDirectory { directory in
            #expect(throws: (any Error).self) { try Silence.load(from: directory) }
            try silence.save(to: directory)
            try silence.save(to: directory)

            #expect(try Silence.load(from: directory) == silence)
            let text = try String(
                contentsOf: directory.appending(path: "silence.json"), encoding: .utf8)
            #expect(text.contains(mailHash))
            for secret in ["tk_test", "ntfy.example", "\"mail"] {
                #expect(!text.contains(secret))
            }
        }
    }

    /// The server may not know yet that the topic is off.
    @Test func notificationsOfATopicThatIsOffAreSilent() throws {
        var configuration = try configuration(server: "https://ntfy.example", topics: "mail")
        let urgent = PushPayload([
            "aps": ["interruption-level": "time-sensitive"], "ntfy": ["topic": mailHash],
        ])
        #expect(!Silence(configuration).isQuiet(urgent))

        configuration.first.topics[0].isEnabled = false

        #expect(Silence(configuration).isQuiet(urgent))
        #expect(configuration.topic(of: urgent)?.isEnabled == false)
    }

    @Test func notificationAboutANewerMessageStays() {
        let removals = ["a", "b", "c", "gone"].map { Removal(sample($0, time: 10)) }
        let times = zip(removals, [9, 10, 11]).map { ($0.notificationID, $1) }

        let identifiers = Removal.identifiers(
            for: removals, onScreen: Dictionary(uniqueKeysWithValues: times))

        #expect(identifiers == removals.prefix(2).map(\.notificationID))
    }

    @Test func anythingCanBeMissingFromANotification() throws {
        let removal = PushPayload([
            "aps": ["content-available": 1], "ntfy": ["remove": ["a": 5]],
        ])
        #expect(removal.removals == [Removal(notificationID: "a", time: 5)])
        #expect(removal.messageID == nil && removal.isOnlyRemoval)
        #expect(PushPayload(["ntfy": ["message_id": "m1", "time": 7]]).time == 7)

        for content in [[:], ["ntfy": "text"], ["ntfy": ["remove": 1]]] as [[String: Any]] {
            let payload = PushPayload(content)
            #expect(payload.removals == [])
            #expect(try configuration(server: "https://ntfy.example").topic(of: payload) == nil)
        }
    }

    @Test func messageIsFetchedFromItsTopic() async throws {
        let line = #"{"id":"m1","time":5,"event":"message","topic":"mail","message":"two"}"#
        let server = try await LocalServer(reply: reply("200 OK", line + "\n"))
        let configuration = try configuration(
            server: server.address, topics: "cron mail", token: "tk_test")

        let message = try await configuration.message(for: payload(server: server.address))

        #expect(message == Message(id: "m1", time: 5, topic: "mail", text: "two"))
        let request = try await server.requests.first(1)[0]
        #expect(request.hasPrefix("GET /mail/json?poll=1&id=m1 "))
        #expect(request.lowercased().contains("authorization: bearer tk_test"))
    }

    @Test func messageIsFetchedFromItsServerWithTheTokenForIt() async throws {
        let line = #"{"id":"m1","time":5,"event":"message","topic":"mail","message":"two"}"#
        let server = try await LocalServer(reply: reply("200 OK", line + "\n"))
        var configuration = try configuration(
            server: "http://127.0.0.1:1", topics: "mail", token: "tk_first")
        _ = try configuration.add(server.address, topics: "mail", token: "tk_second")

        let message = try await configuration.message(for: payload(server: server.address))

        #expect(message?.text == "two")
        let request = try await server.requests.first(1)[0]
        #expect(request.contains("tk_second") && !request.contains("tk_first"))
    }

    @Test func missingMessageIsAskedForTwice() async throws {
        let server = try await LocalServer(reply: reply("200 OK"))
        let configuration = try configuration(server: server.address, topics: "mail")

        let message = try await configuration.message(
            for: payload(server: server.address), retry: .milliseconds(1))

        #expect(message == nil)
        #expect(try await server.requests.first(2).count == 2)
    }

    /// The second one is what a proxy says while the server starts.
    @Test(arguments: [("403 Forbidden", 1), ("502 Bad Gateway", 4)])
    func onlyATemporaryErrorIsWorthAnotherAttempt(status: String, attempts: Int) async throws {
        let server = try await LocalServer(reply: reply(status))
        let configuration = try configuration(server: server.address, topics: "mail")

        await #expect(throws: ServerError.self) {
            try await configuration.message(
                for: payload(server: server.address), retry: .milliseconds(1))
        }

        #expect(await server.stop().count == attempts)
    }

    @Test func messageIsFoundOnceTheServerIsBack() async throws {
        let line = #"{"id":"m1","time":5,"event":"message","topic":"mail","message":"two"}"#
        let server = try await LocalServer(
            reply: reply("200 OK", line + "\n"), failures: 2)
        let configuration = try configuration(server: server.address, topics: "mail")

        let message = try await configuration.message(
            for: payload(server: server.address), retry: .milliseconds(1))

        #expect(message?.text == "two")
    }
}

@MainActor
@Suite(.timeLimit(.minutes(1))) struct PushRegistrationTests {
    private func registration(in directory: URL, delay: Duration = .milliseconds(1))
        -> PushRegistration
    {
        PushRegistration(
            directory: directory, environment: .development, version: "1.2.3", delay: delay)
    }

    /// - Returns: The status of the first server
    private func finished(_ registration: PushRegistration) async -> PushStatus {
        await registration.finish()
        return registration.status(of: Configuration().first.id)
    }

    /// The body of a request, as a dictionary.
    private func fields(_ request: String) throws -> NSDictionary {
        let body = try #require(request.split(separator: "\r\n\r\n").last)
        return try #require(
            try JSONSerialization.jsonObject(with: Data(body.utf8)) as? NSDictionary)
    }

    @Test func phoneIsRegisteredWithItsEnabledTopicsAndKeepsItsIdentifier() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(
                reply: reply("200 OK", #"{"success":true,"id":"d_1","rejected":[]}"#))
            var settings = try configuration(
                server: server.address, topics: "mail noisy", token: "tk_test")
            settings.first.topics[1].isEnabled = false

            // The second one is a new start of the app.
            for _ in 1...2 {
                let registration = registration(in: directory)
                registration.update(settings, deviceToken: deviceToken)
                #expect(await finished(registration) == .registered)
            }

            let requests = try await server.requests.first(2)
            #expect(requests[0].hasPrefix("POST /v1/devices "))
            #expect(requests[0].lowercased().contains("authorization: bearer tk_test"))
            let expected: [String: Any] = [
                "fid": "00abff", "platform": "apns-sandbox", "version": "1.2.3",
                "delivery": "device", "topics": [["topic": "mail"]],
            ]
            #expect(try fields(requests[0]) == expected as NSDictionary)
            #expect(
                try fields(requests[1])
                    == expected.merging(["id": "d_1"]) { $1 } as NSDictionary)
        }
    }

    @Test func changesInQuickSuccessionAreSentOnce() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: reply("200 OK", #"{"id":"d_1"}"#))
            let registration = registration(in: directory, delay: .milliseconds(50))

            for topics in ["a", "a b", "a b c"] {
                registration.update(
                    try configuration(server: server.address, topics: topics),
                    deviceToken: deviceToken)
            }

            #expect(await finished(registration) == .registered)
            let request = try fields(try await server.requests.first(1)[0])
            #expect((request["topics"] as? [Any])?.count == 3)
        }
    }

    @Test func oldServerIsToldWhenANewOneIsUsed() async throws {
        try await withDirectory { directory in
            let old = try await LocalServer(reply: reply("200 OK", #"{"id":"d_old"}"#))
            let new = try await LocalServer(reply: reply("200 OK", #"{"id":"d_new"}"#))
            let registration = registration(in: directory)

            for server in [old, new, old] {
                registration.update(
                    try configuration(server: server.address, token: "tk_test"),
                    deviceToken: deviceToken)
                #expect(await finished(registration) == .registered)
            }

            let goodbye = try await old.requests.first(2)[1]
            #expect(goodbye.hasPrefix("DELETE /v1/devices/d_old "))
            // The token in the settings is for the new server.
            #expect(!goodbye.contains("tk_test"))
            let requests = try await new.requests.first(2)
            #expect(try fields(requests[0])["id"] == nil)
            #expect(requests[1].hasPrefix("DELETE /v1/devices/d_new "))
        }
    }

    /// Otherwise, nobody would know the identifier that is needed to tell it to stop.
    @Test func oldServerIsToldEvenIfItWasStillAnswering() async throws {
        try await withDirectory { directory in
            let old = try await LocalServer(
                reply: reply("200 OK", #"{"id":"d_old"}"#), delay: 0.1)
            let new = try await LocalServer(reply: reply("200 OK", #"{"id":"d_new"}"#))
            let registration = registration(in: directory)

            registration.update(try configuration(server: old.address), deviceToken: deviceToken)
            #expect(try await old.requests.first(1)[0].hasPrefix("POST "))
            registration.update(try configuration(server: new.address), deviceToken: deviceToken)

            #expect(await finished(registration) == .registered)
            #expect(
                try await old.requests.first(1)[0].hasPrefix("DELETE /v1/devices/d_old "))
        }
    }

    /// The server finds the phone by its device token, and answers with the same identifier.
    @Test func phoneStaysRegisteredIfTheServerOnlyHasANewName() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: reply("200 OK", #"{"id":"d_1"}"#))
            let registration = registration(in: directory)
            let port = try #require(server.address.split(separator: ":").last)

            for address in [server.address, "http://localhost:\(port)", server.address] {
                registration.update(
                    try configuration(server: address), deviceToken: deviceToken)
                #expect(await finished(registration) == .registered)
            }

            let requests = try await server.requests.first(3)
            #expect(requests.allSatisfy { $0.hasPrefix("POST ") })
        }
    }

    /// The last topic can be removed while the server is being told about it.
    @Test func serverIsToldThatTheLastTopicIsGoneIfItMayKnowThePhone() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: reply("200 OK", #"{"id":"d_1"}"#), delay: 0.1)
            let registration = registration(in: directory)
            let empty = try configuration(server: server.address, topics: "")

            registration.update(empty, deviceToken: deviceToken)
            #expect(await finished(registration) == .unknown)

            registration.update(try configuration(server: server.address), deviceToken: deviceToken)
            let first = try await server.requests.first(1)[0]
            #expect(try fields(first)["topics"] as? [[String: String]] == [["topic": "cron"]])
            registration.update(empty, deviceToken: deviceToken)

            #expect(await finished(registration) == .registered)
            let second = try await server.requests.first(1)[0]
            #expect(try fields(second)["topics"] as? [[String: String]] == [])
            #expect(try fields(second)["id"] as? String == "d_1")
        }
    }

    @Test func everyServerIsToldAboutItsOwnTopicsAndOnlyAboutChanges() async throws {
        try await withDirectory { directory in
            let first = try await LocalServer(reply: reply("200 OK", #"{"id":"d_first"}"#))
            let second = try await LocalServer(reply: reply("200 OK", #"{"id":"d_second"}"#))
            let registration = registration(in: directory)
            var settings = try configuration(
                server: first.address, topics: "mail", token: "tk_first")
            let id = try settings.add(second.address, topics: "builds", token: "tk_second")

            registration.update(settings, deviceToken: deviceToken)
            #expect(await finished(registration) == .registered)
            #expect(registration.status(of: id) == .registered)

            // Quiet hours are not the business of a server.
            settings.first.topics[0].quietHours = quietHours()
            registration.update(settings, deviceToken: deviceToken)
            await registration.finish()
            settings.first.topics[0].isEnabled = false
            registration.update(settings, deviceToken: deviceToken)
            #expect(registration.status(of: id) == .registered)
            await registration.finish()
            settings.remove(id)
            registration.update(settings, deviceToken: deviceToken)
            await registration.finish()
            #expect(registration.status(of: id) == .unknown)

            let (toFirst, toSecond) = (await first.stop(), await second.stop())
            let topics = try toFirst.map { try fields($0)["topics"] as? [[String: String]] }
            #expect(topics == [[["topic": "mail"]], []])
            #expect(toFirst.allSatisfy { $0.contains("tk_first") && !$0.contains("tk_second") })
            #expect(toSecond.count == 2)
            #expect(
                try fields(toSecond[0])["topics"] as? [[String: String]] == [["topic": "builds"]])
            #expect(toSecond[0].contains("tk_second"))
            #expect(toSecond[1].hasPrefix("DELETE /v1/devices/d_second "))
        }
    }

    /// The second answer is from ntfy.sh, which only knows phones that use Google's service.
    @Test(arguments: ["404 Not Found", "400 Bad Request"])
    func serverWithoutOurAdditionsIsNotAFailureAndNotAskedAgain(status: String) async throws {
        try await withDirectory { directory in
            let other = try await LocalServer(reply: reply(status))
            let registration = registration(in: directory)
            // The other one is asked again, because that may help.
            var settings = try configuration(server: other.address)
            let id = try settings.add("http://localhost:1")

            for _ in 1...2 {
                registration.update(settings, deviceToken: deviceToken)
                #expect(await finished(registration) == .unsupported)
                guard case .failed = registration.status(of: id) else {
                    Issue.record("expected a failure")
                    return
                }
            }

            #expect(await other.stop().count == 1)
        }
    }

    @Test func oldServerThatDoesNotAnswerIsToldLater() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: reply("200 OK", #"{"id":"d_new"}"#))
            let gone = try await LocalServer(reply: reply("404 Not Found"))
            let busy = try await LocalServer(reply: reply("502 Bad Gateway"))
            let file = directory.appending(path: "registration.json")
            let later = """
                {"server":"http://127.0.0.1:1","id":"d_dead"},
                {"server":"\(busy.address)","id":"d_busy"}
                """
            let state = """
                {"current":{"server":"\(server.address)","id":"d_new"},
                "old":[\(later),{"server":"\(gone.address)","id":"d_gone"}]}
                """
            try Data(state.utf8).write(to: file)
            let registration = registration(in: directory)

            registration.update(
                try configuration(server: server.address), deviceToken: deviceToken)

            #expect(await finished(registration) == .registered)
            #expect(try await gone.requests.first(1)[0].hasPrefix("DELETE /v1/devices/d_gone "))
            let saved = try #require(
                try JSONSerialization.jsonObject(with: Data(contentsOf: file)) as? NSDictionary)
            let new = #"{"server":"\#(server.address)","id":"d_new"}"#
            let expected = try JSONSerialization.jsonObject(with: Data("[\(later),\(new)]".utf8))
            #expect(saved["registrations"] as? NSArray == expected as? NSArray)
        }
    }

    @Test func oldServerIsToldEvenIfThereAreNoTopicsAnymore() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: reply("200 OK"))
            let state = #"{"old":[{"server":"\#(server.address)","id":"d_old"}]}"#
            try Data(state.utf8).write(to: directory.appending(path: "registration.json"))
            let registration = registration(in: directory)

            registration.update(Configuration(), deviceToken: deviceToken)

            #expect(await finished(registration) == .unknown)
            #expect(await server.stop().map { $0.hasPrefix("DELETE /v1/devices/d_old ") } == [true])
        }
    }

    @Test func refusedTopicsAreReportedButThePhoneIsKnown() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(
                reply: reply("200 OK", #"{"id":"d_1","rejected":[{"topic":"work","code":403}]}"#))
            let registration = registration(in: directory)

            registration.update(
                try configuration(server: server.address, topics: "cron work"),
                deviceToken: deviceToken)

            #expect(
                await finished(registration) == .failed("No access to work: check the token."))
            #expect(
                try String(
                    contentsOf: directory.appending(path: "registration.json"),
                    encoding: .utf8
                ).contains("d_1"))
        }
    }

    /// A phone that is set up from a backup of this one must not take its place.
    @Test func registrationIsNotInBackups() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: reply("200 OK", #"{"id":"d_1"}"#))
            let registration = registration(in: directory)
            for _ in 1...2 {
                registration.update(
                    try configuration(server: server.address), deviceToken: deviceToken)
                await registration.finish()
            }

            let file = directory.appending(path: "registration.json")
            let values = try file.resourceValues(forKeys: [.isExcludedFromBackupKey])
            #expect(values.isExcludedFromBackup == true)
        }
    }

    @Test(arguments: [
        ("429 Too Many Requests", "Too many changes. Try again in a few minutes."),
        ("409 Conflict", "The server answered with error 409."),
    ])
    func refusalIsExplained(status: String, reason: String) async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: reply(status))
            let registration = registration(in: directory)

            registration.update(
                try configuration(server: server.address), deviceToken: deviceToken)

            #expect(await finished(registration) == .failed(reason))
        }
    }

    @Test(arguments: [
        ("<key>aps-environment</key>\n\t\t<string>development</string>", "apns-sandbox"),
        ("<key>aps-environment</key><string>production</string>", "apns"),
    ])
    func environmentIsReadFromTheSignature(profile: String, platform: String) {
        // A real profile starts and ends with bytes that are not text.
        let data = Data([0x30, 0x82, 0xff]) + Data(profile.utf8) + Data([0xfe])

        #expect(PushEnvironment(provisioningProfile: data).rawValue == platform)
        #expect(PushEnvironment(provisioningProfile: nil) == .production)
    }
}
