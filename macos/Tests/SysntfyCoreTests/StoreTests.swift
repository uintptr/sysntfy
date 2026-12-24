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

        try store.markRead(id: "b")
        #expect(try store.unread() == Unread(count: 1, isUrgent: false))

        try store.markAllRead()
        #expect(try store.unread() == Unread())
    }

    @Test func redeliveredMessageStaysRead() throws {
        let store = try store(sample("a"))
        try store.markRead(id: "a")

        try store.insert(sample("a"))

        #expect(try store.unread().count == 0)
        #expect(try store.ids() == ["a"])
    }

    @Test func deletedMessageDoesNotComeBack() throws {
        let store = try store(sample("a", time: 1), sample("b", time: 2, priority: 5))

        try store.delete(id: "b")
        try store.insert(sample("b", time: 2, priority: 5))

        #expect(try store.ids() == ["a"])
        #expect(try store.unread() == Unread(count: 1, isUrgent: false))
        #expect(try store.latestID() == "b")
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
