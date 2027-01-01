import Foundation
import Testing

@testable import SysntfyCore

private func store(_ messages: Message...) throws -> Store {
    let store = try Store(path: ":memory:")
    for message in messages {
        try store.insert(message)
    }
    return store
}

extension Store {
    fileprivate func ids(limit: Int = 10) throws -> [String] {
        try recent(limit: limit).map(\.id)
    }
}

@Suite struct StoreTests {
    @Test func unreadMessagesAreCountedWithTheirUrgency() throws {
        let store = try store(sample("a", priority: 3), sample("b", priority: 5))
        #expect(try store.unread() == Unread(count: 2, isUrgent: true))

        try store.markRead(id: "b", at: 0)
        #expect(try store.unread() == Unread(count: 1, isUrgent: false))

        #expect(try store.markAllRead().map(\.id) == ["a"])
        #expect(try store.unread() == Unread())
    }

    @Test func quietHoursHideNewMessagesOfTheirTopic() throws {
        func work(_ id: String, time: Int, priority: Int = 3) -> Message {
            var message = sample(id, time: time, priority: priority)
            message.topic = "work"
            return message
        }
        // The quiet hours of the other topic, "cron", started later.
        let quiet = ["work": 10, "cron": 14].mapValues {
            QuietPeriod(start: Date(timeIntervalSince1970: $0), end: nil)
        }
        let store = try store(
            work("before", time: 9), work("hidden", time: 10),
            work("urgent", time: 11, priority: 4), work("deleted", time: 12),
            sample("other", time: 13), sample("other-hidden", time: 14))
        try store.delete(work("deleted", time: 12))

        #expect(
            try store.recent(limit: 10, during: quiet).map(\.id) == ["other", "urgent", "before"])
        #expect(try store.unread(during: quiet) == Unread(count: 3, isUrgent: true))

        #expect(
            try store.markAllRead(during: quiet).map(\.id) == ["before", "urgent", "other"])
        #expect(try store.unread(during: quiet) == Unread())
        #expect(try store.unread() == Unread(count: 2, isUrgent: false))
        #expect(try store.ids() == ["other-hidden", "other", "urgent", "hidden", "before"])
    }

    @Test func redeliveredMessageStaysRead() throws {
        let store = try store(sample("a"))
        try store.markRead(id: "a", at: 0)

        try store.insert(sample("a"))

        #expect(try store.unread().count == 0)
        #expect(try store.ids() == ["a"])
    }

    @Test func messageThatWasReadBeforeItArrivedIsRememberedUntilItExpires() throws {
        let store = try store()
        try store.markRead(id: "old", at: 10)
        try store.markRead(id: "new", at: 20)

        try store.prune(before: 20)
        for id in ["old", "new", "other"] {
            try store.insert(sample(id, time: 20))
        }

        #expect(try store.recent(limit: 10).filter(\.isRead).map(\.id) == ["new"])
    }

    @Test func deletedMessageDoesNotComeBack() throws {
        let store = try store(sample("a", time: 1), sample("b", time: 2, priority: 5))

        try store.delete(sample("b", time: 2, priority: 5))
        try store.insert(sample("b", time: 2, priority: 5))

        #expect(try store.ids() == ["a"])
        #expect(try store.unread() == Unread(count: 1, isUrgent: false))
        #expect(try store.latestID() == "b")
    }

    @Test func readingFromTheServerCoversAllUpdatesButOnlyOnce() throws {
        func backup(_ id: String) -> Message {
            var message = sample(id, time: 1)
            message.sequenceID = "backup"
            return message
        }
        let store = try Store(path: ":memory:")
        for message in [sample("a", time: 1), backup("start"), backup("end")] {
            try store.insert(message)
        }

        #expect(try store.apply(reading: backup("reading")))
        #expect(try store.recent(limit: 10).map(\.isRead) == [true, true, false])
        #expect(try store.latestID() == "reading")

        try store.insert(backup("next"))
        #expect(try !store.apply(reading: backup("reading")))
        #expect(try store.unread().count == 2)
    }

    @Test func doneMessagesAreTheReadAndDeletedOnes() throws {
        let store = try Store(path: ":memory:")
        for (id, time) in [("old", 1), ("read", 5), ("deleted", 5), ("unread", 5)] {
            try store.insert(sample(id, time: time))
        }
        try store.markRead(id: "old", at: 9)
        try store.markRead(id: "read", at: 9)
        try store.markRead(id: "tapped", at: 9)
        try store.delete(sample("deleted", time: 5))

        #expect(try store.done(since: 5) == ["read", "deleted", "tapped"])
    }

    @Test func deletionFromTheServerRemovesAllUpdatesButOnlyOnce() throws {
        func backup(_ id: String, topic: String = "cron") -> Message {
            var message = sample(id, time: 1)
            message.topic = topic
            message.sequenceID = "backup"
            return message
        }
        let store = try store(
            sample("a", time: 1), backup("start"), backup("other", topic: "work"), backup("end"))

        #expect(try store.apply(deletion: backup("deletion")))
        #expect(try store.ids() == ["other", "a"])
        #expect(try store.unread().count == 2)
        #expect(try store.latestID() == "deletion")

        try store.insert(backup("next"))
        #expect(try !store.apply(deletion: backup("deletion")))
        #expect(try store.ids() == ["next", "other", "a"])
    }

    @Test func discardedMessageNeverShowsUpButMovesTheResumePoint() throws {
        let store = try store(sample("a", time: 1))

        try store.discard(sample("b", time: 2, priority: 5))
        try store.insert(sample("b", time: 2, priority: 5))
        try store.discard(sample("a", time: 1))

        #expect(try store.ids() == ["a"])
        #expect(try store.unread().count == 1)
        #expect(try store.latestID() == "b")
    }

    @Test func recentMessagesAreNewestFirstAndLimited() throws {
        let store = try store(
            sample("b", time: 2), sample("a", time: 1), sample("c", time: 2))

        #expect(try store.ids(limit: 2) == ["c", "b"])
    }

    @Test func latestMessageIsTheLastToArrive() throws {
        #expect(try store().latestID() == nil)
        #expect(try store(sample("new", time: 9), sample("late", time: 1)).latestID() == "late")
    }

    @Test func oldMessagesAndImagesAreRemoved() throws {
        let store = try store(sample("old", time: 10), sample("new", time: 20))
        let old = try #require(URL(string: "https://old.example"))
        let new = try #require(URL(string: "https://new.example"))
        try store.saveImage(old, Data([1]), at: 10)
        try store.saveImage(new, Data([0, 2]), at: 20)

        try store.prune(before: 20)

        #expect(try store.ids() == ["new"])
        #expect(try store.image(old) == nil)
        #expect(try store.image(new) == Data([0, 2]))
    }

    @Test func messageSurvivesStorageWhateverItsCharacters() throws {
        var message = sample("a")
        message.title = "it's \"quoted\" \u{1F389}"

        #expect(try store(message).recent(limit: 1).first?.message == message)
    }

    @Test func unusableFileIsReported() {
        #expect(throws: StoreError.self) { try Store(path: "/nonexistent/history.db") }
    }
}
