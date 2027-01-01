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

/// Wait until something that happens in the background is done.
@MainActor
private func eventually(_ condition: () -> Bool) async throws {
    while !condition() {
        try await Task.sleep(for: .milliseconds(5))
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
            settings.topics[1].isEnabled = false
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
            settings.topics[1].quietHours = quietHours(days: [])
            try session.save(settings)
            session.loadHistory()
            let now = Int(time.timeIntervalSince1970)
            var work = sample("work", time: now)
            work.topic = "work"

            session.receive(work, sample("cron", time: now))
            session.markAllRead()
            #expect(session.quietPeriods.mapValues(\.end) == ["work": morning])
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
            settings.topics[1].quietHours.isEnabled = false
            try session.save(settings)
            #expect(session.ids == ["cron", "work"])
        }
    }

    @Test func quietHoursOnlyHideMessagesWhereThatIsWanted() async throws {
        try await withDirectory { directory in
            var settings = try configuration(server: deadServer)
            settings.topics[0].quietHours = quietHours(days: Set(1...7))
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

            try await eventually { session.failedDeletion != nil }

            session.unloadHistory()
            #expect(session.failedDeletion == nil)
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

    @Test func failedDeletionIsForgottenWhenTheAppIsLeft() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory)
            try session.save(configuration(server: deadServer))
            session.loadHistory()
            session.receive(sample("a"))
            session.delete("a")
            try await eventually { session.failedDeletion != nil }

            session.pause()

            #expect(session.failedDeletion == nil)
        }
    }

    /// iOS stops the app soon after the user has left it.
    @Test func everythingTheUserDidCanBeWaitedFor() async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory)
            try session.save(configuration(server: deadServer))
            session.loadHistory()
            var question = sample("question")
            question.actions = [.http(HTTPAction(label: "Yes", url: deadServer))]
            session.receive(sample("a"), question)

            session.delete("a")
            session.answer("question", index: 0)
            session.pause()
            await session.finish()

            #expect(session.failedDeletion != nil)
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

            settings.topics[0].isEnabled = false
            try session.save(settings)
            #expect(session.status != .connecting)

            try session.save(Configuration())
            #expect(session.status == .noTopics)
            #expect(session.configuration == Configuration())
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
