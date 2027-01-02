import Foundation
import Testing

@testable import SysntfyCore

/// Nothing listens on this port, so every connection is refused.
private let deadServer = "http://127.0.0.1:1"

extension Session {
    fileprivate var ids: [String] { messages.map(\.id) }

    /// Process messages, as if they came from the server.
    fileprivate func receive(_ messages: Message...) {
        for message in messages {
            receive(.message(message))
        }
    }
}

@MainActor
@Suite(.timeLimit(.minutes(1))) struct SessionTests {
    @Test func messagesAreCountedAtOnceAndListedWhileTheHistoryIsLoaded() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory)
            #expect(session.status == .noTopics)

            session.receive(.online)
            session.receive(sample("a"))
            #expect(session.status == .online)
            #expect(session.unread.count == 1)
            #expect(session.ids == [])

            session.loadHistory()
            session.receive(sample("b"))
            #expect(session.ids == ["b", "a"])

            session.markRead("a")
            #expect(session.unread.count == 1)
            session.markAllRead()
            #expect(session.unread.count == 0)

            session.unloadHistory()
            #expect(session.ids == [])
        }
    }

    @Test func ignoredAndExpiredMessagesAreDropped() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory)
            var settings = try configuration(server: deadServer, topics: "cron noisy")
            settings.first.topics[1].isEnabled = false
            try session.save(settings)
            session.loadHistory()
            let now = Int(Date.now.timeIntervalSince1970)
            var noisy = sample("noisy", priority: 5)
            noisy.topic = "noisy"
            let old = sample("old", time: now - (Session.historyDays + 1) * 86_400, priority: 5)
            let recent = sample("recent", time: now - (Session.historyDays - 1) * 86_400)

            session.receive(noisy, old, recent)

            #expect(session.ids == ["recent"])
            #expect(session.unread == Unread(count: 1, isUrgent: false))
        }
    }

    @Test func hiddenMessagesShowUpAfterTheQuietHours() async throws {
        try await withDirectory { directory in
            let morning = try #require(
                Calendar.current.date(minutesAfterMidnight: 9 * 60, on: .now))
            var time = morning - 60
            let session = try Session(directory: directory, now: { time })
            var settings = try configuration(server: deadServer, topics: "cron work")
            settings.first.topics[1].quietHours = quietHours(days: [])
            try session.save(settings)
            session.loadHistory()
            let now = Int(time.timeIntervalSince1970)
            var work = sample("work", time: now)
            work.topic = "work"

            session.receive(work, sample("cron", time: now))
            session.markAllRead()
            #expect(
                session.quietPeriods.mapValues(\.end) == [
                    TopicID(server: session.configuration.first.id, name: "work"): morning
                ])
            #expect(session.ids == ["cron"])
            #expect(session.unread.count == 0)

            time = morning
            session.receive(.online)
            #expect(session.quietPeriods.isEmpty)
            #expect(session.ids == ["cron", "work"])
            #expect(session.unread.count == 1)

            time = morning - 60
            session.receive(.online)
            #expect(session.ids == ["cron"])
            settings.first.topics[1].quietHours.isEnabled = false
            try session.save(settings)
            #expect(session.ids == ["cron", "work"])
        }
    }

    @Test func quietHoursOnlyHideMessagesWhereThatIsWanted() async throws {
        try await withDirectory { directory in
            var settings = try configuration(server: deadServer)
            settings.first.topics[0].quietHours = quietHours(days: Set(1...7))
            for (hides, ids) in [(true, []), (false, ["a"])] {
                let session = try Session(
                    directory: directory, isPaused: true, hidesQuietMessages: hides)
                try session.save(settings)
                session.loadHistory()
                session.receive(sample("a"))
                #expect(session.ids == ids)
                #expect(session.unread.count == ids.count)
            }
        }
    }

    @Test func olderMessagesAreLoadedPageByPage() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory)
            for index in 0...Session.pageLength {
                session.receive(sample("\(index)"))
            }

            session.loadHistory()
            #expect(session.messages.count == 100)
            #expect(session.hasOlder)

            session.loadOlder()
            #expect(session.messages.count == 101)
            #expect(!session.hasOlder)
        }
    }

    @Test func deletionIsImmediateHereEvenIfTheServerIsUnreachable() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory)
            try session.save(configuration(server: deadServer))
            session.loadHistory()
            session.receive(sample("a"), sample("b"))

            session.delete("a")
            #expect(session.ids == ["b"])
            #expect(session.unread.count == 1)
            #expect(session.failedDeletion == nil)

            try await eventually { session.hasWaitingDeletions }
            #expect(session.failedDeletion == nil)
        }
    }

    /// For example, the phone changes from Wi-Fi to the mobile network.
    @Test func deletionIsTriedAgainAfterAMoment() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: accepted, failures: 2)
            let session = try Session(directory: directory, isPaused: true)
            session.deletionRetries = [.milliseconds(1), .milliseconds(1), .seconds(60)]
            try session.save(configuration(server: server.address))
            session.loadHistory()
            session.receive(sample("a"))

            session.delete("a")
            await session.finish()

            #expect(!session.hasWaitingDeletions)
            let requests = await server.stop()
            #expect(requests.count == 3)
            #expect(requests.allSatisfy { $0.hasPrefix("DELETE /cron/a ") })
        }
    }

    @Test func deletionsWaitForTheServerEvenIfTheAppIsClosed() async throws {
        try await withDirectory { directory in
            @MainActor func open(_ address: String) throws -> Session {
                let session = try Session(directory: directory, isPaused: true)
                session.deletionRetries = []
                try session.save(configuration(server: address))
                session.loadHistory()
                return session
            }
            let closed = try open(deadServer)
            closed.receive(sample("a"), sample("b"), sample("c"))
            closed.delete("a")
            closed.delete("b")
            await closed.finish()
            #expect(closed.hasWaitingDeletions)

            let server = try await LocalServer(reply: accepted)
            let session = try open(server.address)
            #expect(session.hasWaitingDeletions)
            // The messages from before may not be here yet.
            session.receive(.online)
            await session.finish()
            #expect(session.hasWaitingDeletions)
            session.receive(.caughtUp)
            await session.finish()

            #expect(!session.hasWaitingDeletions)
            session.receive(.caughtUp)
            await session.finish()
            let paths = await server.stop().compactMap {
                $0.split(separator: " ").dropFirst().first
            }
            #expect(paths == ["/cron/a", "/cron/b"])
        }
    }

    /// The server would delete them together, but the user has not seen the newer one.
    @Test func newerUpdateOfTheMessageEndsAWaitingDeletion() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: accepted, failures: 1)
            let session = try Session(directory: directory, isPaused: true)
            session.deletionRetries = []
            try session.save(configuration(server: server.address))
            session.loadHistory()
            let message = sample("a")
            var update = sample("b")
            update.sequenceID = "a"
            session.receive(message)
            session.delete("a")
            await session.finish()
            #expect(session.hasWaitingDeletions)

            // The server can repeat the message itself.
            session.receive(message)
            #expect(session.hasWaitingDeletions)
            session.receive(update)
            session.receive(.caughtUp)
            await session.finish()

            #expect(!session.hasWaitingDeletions)
            #expect(session.ids == ["b"])
            #expect(await server.stop().count == 1)
        }
    }

    /// Other devices may show it.
    @Test func newerUpdateFromAnIgnoredTopicAlsoEndsAWaitingDeletion() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory, isPaused: true)
            session.deletionRetries = []
            var settings = try configuration(server: deadServer)
            try session.save(settings)
            session.loadHistory()
            let message = sample("a")
            var update = sample("b")
            update.sequenceID = "a"
            session.receive(message)
            session.delete("a")
            await session.finish()
            settings.first.topics[0].isEnabled = false
            try session.save(settings)

            // The server can repeat the message itself.
            session.receive(message)
            #expect(session.hasWaitingDeletions)
            session.receive(update)

            #expect(!session.hasWaitingDeletions)
        }
    }

    /// The phone slept during the pause, and may have missed a newer update.
    @Test func deletionWaitsForTheConnectionIfThePauseWasTooLong() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: accepted, failures: 1)
            var time = Date.now
            let session = try Session(directory: directory, isPaused: true, now: { time })
            session.deletionRetries = [.milliseconds(1)]
            try session.save(configuration(server: server.address))
            session.loadHistory()
            session.receive(sample("a"))

            session.delete("a")
            time += 3600
            await session.finish()
            #expect(session.hasWaitingDeletions)
            session.receive(.caughtUp)
            await session.finish()

            #expect(!session.hasWaitingDeletions)
            #expect(await server.stop().count == 2)
        }
    }

    /// The server may have got the newer update after the deletion of the older one.
    @Test func newerUpdateThatIsDeletedDuringADeletionIsSentAgain() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: accepted, delay: 0.1)
            let session = try Session(directory: directory, isPaused: true)
            session.deletionRetries = [.milliseconds(1)]
            try session.save(configuration(server: server.address))
            session.loadHistory()
            var update = sample("b")
            update.sequenceID = "a"
            session.receive(sample("a"))
            session.delete("a")
            _ = try await server.requests.first(1)

            session.receive(update)
            session.delete("b")
            await session.finish()
            session.receive(.caughtUp)
            await session.finish()

            // Once more, and not each time.
            #expect(await server.stop().count == 1)
        }
    }

    /// The server got the deletion, but its reply was lost.
    @Test func deletionThatComesBackDoesNotWaitAnymore() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory, isPaused: true)
            session.deletionRetries = []
            try session.save(configuration(server: deadServer))
            session.loadHistory()
            session.receive(sample("a"))
            session.delete("a")
            await session.finish()
            #expect(session.hasWaitingDeletions)

            var deletion = sample("deletion")
            deletion.sequenceID = "a"
            session.receive(.deletion(deletion))

            #expect(!session.hasWaitingDeletions)
        }
    }

    @Test func readingOnAnotherDeviceMarksTheMessageHere() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory, isPaused: true)
            session.loadHistory()
            var removals: [Removal] = []
            session.onRemoval = { removals += $0 }
            var reading = sample("reading")
            reading.sequenceID = "a"

            session.receive(.message(sample("a")))
            session.receive(.message(sample("b")))
            session.receive(.reading(reading))
            session.receive(.reading(reading))

            #expect(Set(session.messages.filter(\.isRead).map(\.id)) == ["a"])
            #expect(session.unread.count == 1)
            await session.finish()
            #expect(removals == [Removal(reading)])
        }
    }

    /// A notification can be slower than the deletion of its message.
    @Test func deletedMessageStillCountsAsReceived() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory, isPaused: true)
            session.loadHistory()
            #expect(!session.hasReceived("a"))

            session.receive(.message(sample("a")))
            #expect(session.hasReceived("a"))
            session.delete("a")

            #expect(session.messages.isEmpty)
            #expect(session.hasReceived("a"))
        }
    }

    @Test func deletionOnAnotherDeviceRemovesTheMessageHere() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory)
            session.loadHistory()
            var deletion = sample("deletion")
            deletion.sequenceID = "a"

            session.receive(sample("a"), sample("b"))
            session.receive(.deletion(deletion))

            #expect(session.ids == ["b"])
            #expect(session.unread.count == 1)
        }
    }

    @Test func notificationsOfDeletedAndReadMessagesAreTakenAway() async throws {
        try await withDirectory { directory in
            let now = Int(Date.now.timeIntervalSince1970)
            let clock = Date(timeIntervalSince1970: TimeInterval(now + 5))
            let session = try Session(directory: directory, isPaused: true, now: { clock })
            session.deletionRetries = []
            try session.save(configuration(server: deadServer))
            session.loadHistory()
            var removed: [Removal] = []
            session.onRemoval = { removed += $0 }
            let messages = ["a", "b", "c", "d"].enumerated().map { sample($1, time: now - $0) }
            var deletion = sample("deletion", time: now + 1)
            deletion.sequenceID = "c"
            for message in messages { session.receive(message) }

            session.markRead("a")
            session.delete("b")
            // The server repeats deletions, but by then there may be a newer notification.
            session.receive(.deletion(deletion))
            session.receive(.deletion(deletion))
            session.markAllRead()
            await session.finish()

            #expect(removed.map(\.notificationID) == messages.map(\.notificationID))
            // With the time, a notification about a newer update can stay. But deleting a message
            // here also deletes the newer updates.
            #expect(removed.map(\.time) == [now, now + 5, now + 1, now - 3])
        }
    }

    /// The time of a message comes from the server, whose clock can be ahead.
    @Test func notificationOfADeletedMessageGoesAwayWhateverTheClocksSay() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory, isPaused: true)
            session.deletionRetries = []
            try session.save(configuration(server: deadServer))
            session.loadHistory()
            var removed: [Removal] = []
            session.onRemoval = { removed += $0 }
            let message = sample("a", time: Int(Date.now.timeIntervalSince1970) + 30)
            session.receive(message)

            session.delete("a")
            await session.finish()

            #expect(removed == [Removal(message)])
        }
    }

    @Test func messageCanBeReadBeforeItArrives() async throws {
        try await withDirectory { directory in
            // A tap on its notification opened its link. iOS can stop the app before the user opens
            // it again.
            try Session(directory: directory).markRead("a")

            let session = try Session(directory: directory)
            session.loadHistory()
            session.receive(sample("a"), sample("b"))

            #expect(session.messages.map(\.isRead) == [false, true])
            #expect(session.unread.count == 1)
        }
    }

    /// The app only gets the messages of notifications while it is open. iOS starts it in the
    /// background for the button that deletes one.
    @Test func messageCanBeDeletedInItsNotificationBeforeItArrives() async throws {
        try await withDirectory { directory in
            @MainActor func open(_ address: String) throws -> Session {
                let session = try Session(directory: directory, isPaused: true)
                session.deletionRetries = []
                try session.save(configuration(server: address))
                session.loadHistory()
                return session
            }
            func update(_ id: String, time: Int) -> Message {
                var message = sample(id, time: now + time)
                message.sequenceID = "backup"
                return message
            }
            let now = Int(Date.now.timeIntervalSince1970)
            let closed = try open(deadServer)
            let hash = closed.configuration.first.hash(of: closed.configuration.first.topics[0])
            let payload = PushPayload([
                "ntfy": ["topic": hash, "message_id": "end", "time": now + 2]
            ])
            let badge = Badge(directory: directory)
            #expect(badge.receive(payload, notificationID: "n") == 1)

            closed.delete(payload, sequence: "backup")
            await closed.finish()
            #expect(closed.hasWaitingDeletions)
            #expect(badge.receive(from: closed) == 0)

            let server = try await LocalServer(reply: accepted)
            let session = try open(server.address)
            // The notification only showed the last update, which replaced the first one.
            session.receive(update("start", time: 1), update("end", time: 2), sample("other"))
            #expect(session.ids == ["other"])
            #expect(session.unread.count == 1)
            #expect(session.hasWaitingDeletions)
            session.receive(.caughtUp)
            await session.finish()

            #expect(!session.hasWaitingDeletions)
            session.receive(update("next", time: 3))
            #expect(session.ids == ["next", "other"])
            let requests = await server.stop()
            #expect(requests.count == 1)
            #expect(requests.first?.hasPrefix("DELETE /cron/backup ") == true)
        }
    }

    @Test func newerUpdateEndsTheWaitingDeletionOfANotification() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory, isPaused: true)
            session.deletionRetries = []
            try session.save(configuration(server: deadServer))
            session.loadHistory()
            let message = sample("a")
            var update = sample("b", time: message.time + 1)
            update.sequenceID = "a"
            session.receive(message)
            let hash = session.configuration.first.hash(of: session.configuration.first.topics[0])
            let payload = PushPayload([
                "ntfy": ["topic": hash, "message_id": "a", "time": message.time]
            ])

            session.delete(payload, sequence: "a")
            await session.finish()
            #expect(session.ids == [])
            #expect(session.hasWaitingDeletions)
            session.receive(update)

            #expect(session.ids == ["b"])
            #expect(!session.hasWaitingDeletions)
        }
    }

    /// The server would delete the newer update too, whose notification is late.
    @Test func deletionOfANotificationFirstLooksForNewerUpdates() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: accepted)
            let session = try Session(directory: directory, isPaused: true)
            try session.save(configuration(server: server.address))
            session.loadHistory()
            let hash = session.configuration.first.hash(of: session.configuration.first.topics[0])
            let running = sample("running")
            var failed = sample("failed", time: running.time + 1)
            failed.sequenceID = "running"

            session.delete(
                PushPayload([
                    "ntfy": ["topic": hash, "message_id": "running", "time": running.time]
                ]), sequence: "running")
            await session.finish()
            #expect(session.hasWaitingDeletions)
            session.receive(running, failed)
            session.receive(.caughtUp)
            await session.finish()

            #expect(session.ids == ["failed"])
            #expect(!session.hasWaitingDeletions)
            #expect(await server.stop() == [])
        }
    }

    @Test func notificationFromARemovedTopicIsNotSentAnywhere() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: accepted)
            let session = try Session(directory: directory, isPaused: true)
            try session.save(configuration(server: server.address))

            session.delete(
                PushPayload(["ntfy": ["topic": "other", "message_id": "a", "time": 5]]),
                sequence: "a")
            await session.finish()

            #expect(!session.hasWaitingDeletions)
            #expect(await server.stop() == [])
        }
    }

    /// Each update was counted when its notification arrived, but the last one replaced the others.
    @Test func olderUpdatesOfADeletedNotificationAreNotCounted() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory, isPaused: true)
            session.deletionRetries = []
            try session.save(configuration(server: deadServer))
            let hash = session.configuration.first.hash(of: session.configuration.first.topics[0])
            let id = sample("backup").notificationID
            func payload(_ message: String, time: Int) -> PushPayload {
                PushPayload(["ntfy": ["topic": hash, "message_id": message, "time": time]])
            }
            let now = Int(Date.now.timeIntervalSince1970)
            let badge = Badge(directory: directory)
            #expect(badge.receive(payload("start", time: now), notificationID: id) == 1)
            #expect(badge.receive(payload("end", time: now + 2), notificationID: id) == 2)

            session.delete(payload("end", time: now + 2), sequence: "backup")
            await session.finish()
            for _ in 1...2 {
                #expect(badge.receive(from: session) == 0)
            }

            // Apple can deliver the older one late.
            let late = payload("middle", time: now + 1)
            #expect(badge.receive(late, notificationID: id) == 0)
            #expect(badge.isDone(late, notificationID: id))
            #expect(badge.receive(payload("next", time: now + 3), notificationID: id) == 1)
            #expect(badge.receive(from: session) == 1)
        }
    }

    /// The address of the server is a part of what a notification says about its topic.
    @Test func notificationFromBeforeAChangeOfTheAddressCanBeDeleted() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(reply: accepted)
            let session = try Session(directory: directory, isPaused: true)
            try session.save(configuration(server: server.address))
            session.loadHistory()
            session.receive(sample("a"))

            session.delete(
                PushPayload(["ntfy": ["topic": "old", "message_id": "a", "time": 5]]),
                sequence: "a")
            await session.finish()

            #expect(session.ids == [])
            #expect(await server.stop().first?.hasPrefix("DELETE /cron/a ") == true)
        }
    }

    @Test func refusedDeletionIsForgottenWhenTheAppIsLeft() async throws {
        try await withDirectory { directory in
            let server = try await LocalServer(
                reply: "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
            let session = try Session(directory: directory, isPaused: true)
            try session.save(configuration(server: server.address))
            session.loadHistory()
            session.receive(sample("a"))
            session.delete("a")
            await session.finish()
            #expect(session.failedDeletion == "Access denied: check the token.")
            #expect(!session.hasWaitingDeletions)

            session.pause(wasOnScreen: false)
            #expect(session.failedDeletion != nil)
            session.pause()

            #expect(session.failedDeletion == nil)
        }
    }

    /// iOS stops the app soon after the user has left it.
    @Test func everythingTheUserDidCanBeWaitedFor() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory)
            session.deletionRetries = []
            try session.save(configuration(server: deadServer))
            session.loadHistory()
            var question = sample("question")
            question.actions = [.http(HTTPAction(label: "Yes", url: deadServer))]
            session.receive(sample("a"), question)

            session.delete("a")
            session.answer("question", index: 0)
            session.pause()
            await session.finish()

            #expect(session.hasWaitingDeletions)
            #expect(session.answerStatus("question", index: 0) != .sending)
        }
    }

    @Test func connectionStopsWhilePausedAndContinuesWhereItWas() async throws {
        try await withDirectory { directory in
            let line =
                #"{"id":"m1","time":\#(Int(Date.now.timeIntervalSince1970)),"#
                + #""event":"message","topic":"cron"}"#
            let server = try await LocalServer(
                reply: "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\n\r\n\(line)\n",
                after: .stayOpen)
            let settings = directory.appending(path: "settings")
            let history = directory.appending(path: "history")
            let session = try Session(directory: settings, history: history, isPaused: true)
            try session.save(try configuration(server: server.address))
            try await Task.sleep(for: .milliseconds(50))
            #expect(session.status == .connecting)

            session.resume()
            try await eventually { session.unread.count == 1 }
            session.pause()
            #expect(session.status == .connecting)
            session.resume()
            try await eventually { session.status == .online }

            // Nothing was asked while it was paused, or there would be one more request first.
            let requests = try await server.requests.first(2)
            #expect(requests[0].hasPrefix("GET /cron/json?since=all "))
            #expect(requests[1].hasPrefix("GET /cron/json?since=m1 "))
            let files = FileManager.default
            #expect(try files.contentsOfDirectory(atPath: settings.path()) == ["config.json"])
            #expect(files.fileExists(atPath: history.appending(path: "history.db").path()))
        }
    }

    @Test func answersAreSentToWebAddressesOnly() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory)
            session.loadHistory()
            var question = sample("a")
            question.actions = ["ftp://example.com", deadServer].map {
                .http(HTTPAction(label: "Yes", url: $0))
            }
            session.receive(question)

            session.answer("a", index: 0)
            #expect(session.answerStatus("a", index: 0) == nil)

            session.answer("a", index: 1)
            #expect(session.answerStatus("a", index: 1) == .sending)
            #expect(session.unread.count == 0)
            try await eventually { session.answerStatus("a", index: 1) != .sending }
            guard case .failed = session.answerStatus("a", index: 1) else {
                Issue.record("expected a failure")
                return
            }
        }
    }

    @Test func savingSettingsReconnectsOnlyIfNeeded() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory)
            var settings = try configuration(server: deadServer)

            try session.save(settings)
            #expect(session.status == .connecting)
            try await eventually { session.status != .connecting }
            guard case .offline = session.status else {
                Issue.record("expected to be offline")
                return
            }

            settings.first.topics[0].isEnabled = false
            try session.save(settings)
            #expect(session.status != .connecting)

            try session.save(Configuration())
            #expect(session.status == .noTopics)
            #expect(session.configuration == Configuration())
        }
    }

    /// A reply with a message, after which the connection stays open.
    private func server(sending id: String) async throws -> LocalServer {
        let line =
            #"{"id":"\#(id)","time":\#(Int(Date.now.timeIntervalSince1970)),"#
            + #""event":"message","topic":"cron"}"#
        return try await LocalServer(
            reply: "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\n\r\n\(line)\n",
            after: .stayOpen)
    }

    @Test func everyServerHasItsOwnConnection() async throws {
        try await withDirectory { directory in
            let (first, second) = (try await server(sending: "a"), try await server(sending: "b"))
            let session = try Session(directory: directory)
            session.loadHistory()
            var settings = try configuration(server: first.address, token: "tk_first")
            try session.save(settings)
            try await eventually { session.ids == ["a"] }
            let id = try settings.add(second.address, token: "tk_second")
            try session.save(settings)
            try await eventually { session.unread.count == 2 && session.status == .online }

            #expect(session.messages.first { $0.id == "b" }?.topic.server == id)
            #expect(session.statuses == ["": .online, id: .online])

            session.delete("b")
            let toSecond = try await second.requests.first(2)
            settings.remove(id)
            try session.save(settings)
            #expect(session.statuses == ["": .online])

            // It did not have to connect again when the other one came and went.
            let toFirst = await first.stop()
            #expect(toFirst.count == 1)
            #expect(toFirst[0].hasPrefix("GET /cron/json?since=all "))
            #expect(toFirst[0].contains("tk_first"))
            // The last message of the first server says nothing about this one.
            #expect(toSecond[0].hasPrefix("GET /cron/json?since=all "))
            #expect(toSecond[1].hasPrefix("DELETE /cron/b "))
            #expect(toSecond.allSatisfy { $0.contains("tk_second") && !$0.contains("tk_first") })
        }
    }

    @Test func statusTellsWhichServerHasAProblem() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory, isPaused: true)
            var settings = try configuration(server: "https://a.example")
            let id = try settings.add("https://b.example")
            try session.save(settings)
            #expect(session.status == .connecting)

            session.receive(.online)
            #expect(session.status == .connecting)
            session.receive(.online, from: id)
            #expect(session.status == .online)
            session.receive(.offline("Oops."), from: id)
            #expect(session.status == .offline("b.example: Oops."))

            // A server without topics is not used.
            settings.first.topics = []
            try session.save(settings)
            session.receive(.offline("Oops."), from: id)
            #expect(session.status == .offline("Oops."))
        }
    }

    @Test func topicsAreTurnedOffForTheirServerOnly() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory, isPaused: true)
            session.loadHistory()
            var settings = try configuration(server: "https://a.example")
            let id = try settings.add("https://b.example")
            settings.first.topics[0].isEnabled = false
            try session.save(settings)

            session.receive(.message(sample("a")))
            session.receive(.message(sample("b")), from: id)

            #expect(session.ids == ["b"])
        }
    }

    /// Its messages stay until they expire, but nobody can be told about them.
    @Test func messagesOfARemovedServerAreOnlyDeletedHere() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory, isPaused: true)
            session.loadHistory()
            var settings = try configuration(server: deadServer)
            let id = try settings.add("http://localhost:1")
            try session.save(settings)
            session.receive(.message(sample("a")), from: id)
            session.receive(.message(sample("b")), from: id)
            settings.remove(id)
            try session.save(settings)
            #expect(session.messages.count == 2)

            session.delete("a")
            session.answer("b", with: Answer(text: "Hi"))
            await session.finish()

            #expect(session.ids == ["b"])
            #expect(session.failedDeletion == nil)
            #expect(!session.hasWaitingDeletions)
            #expect(
                session.answerStatus("b")
                    == .failed(
                        "Your answer was not sent. Its server is not in the settings anymore."))
        }
    }

    @Test func settingsThatCannotBeSavedAreNotUsed() async throws {
        let session = try await withDirectory { try Session(directory: $0) }

        // The directory is gone.
        #expect(throws: (any Error).self) {
            try session.save(configuration(server: "https://ntfy.example"))
        }
        #expect(session.configuration == Configuration())
    }
}
