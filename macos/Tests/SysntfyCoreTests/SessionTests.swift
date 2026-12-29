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
