import Foundation
import Testing

@testable import SysntfyCore

@Suite(.timeLimit(.minutes(1))) struct BadgeTests {
    /// - Parameter topic: Hash of the topic
    private func payload(
        message: String? = nil, topic: String? = nil, time: Int = 5, removals: [String: Int] = [:]
    ) -> PushPayload {
        var fields: [String: Any] = ["remove": removals, "time": time]
        fields["message_id"] = message
        fields["topic"] = topic
        return PushPayload(["ntfy": fields])
    }

    @Test func notificationsAreCountedWithoutTheApp() async throws {
        try await withDirectory { directory in
            let badge = Badge(directory: directory)

            #expect(badge.receive(payload(message: "m1"), notificationID: "n1") == 1)
            // An update of the same message, which is a message of its own in the list.
            #expect(badge.receive(payload(message: "m2"), notificationID: "n1") == 2)
            #expect(badge.receive(payload(message: "m3"), notificationID: "n3") == 3)
            #expect(badge.receive(payload(message: "m3"), notificationID: "n3") == 3)
            // Its topic is not in the settings, so the app will never have it.
            #expect(badge.receive(payload(message: "m4")) == 3)

            #expect(
                badge.receive(payload(message: "m5", removals: ["n1": 6]), notificationID: "n5")
                    == 2)
            #expect(badge.receive(payload(removals: ["n3": 6, "n5": 6, "other": 6])) == 0)
        }
    }

    /// Apple can deliver a deletion late.
    @Test func updateFromAfterADeletionIsCounted() async throws {
        try await withDirectory { directory in
            let badge = Badge(directory: directory)
            _ = badge.receive(payload(message: "first", time: 5), notificationID: "n")
            _ = badge.receive(payload(message: "update", time: 9), notificationID: "n")

            #expect(badge.receive(payload(removals: ["n": 7])) == 1)
        }
    }

    @Test func notificationsAtTheSameMomentAreAllCounted() async throws {
        try await withDirectory { directory in
            await withTaskGroup(of: Void.self) { group in
                for index in 1...50 {
                    let payload = payload(message: "m\(index)")
                    group.addTask {
                        _ = Badge(directory: directory)
                            .receive(payload, notificationID: "n\(index)")
                    }
                }
            }

            #expect(Badge(directory: directory).receive(payload()) == 50)
        }
    }

    @MainActor
    @Test func appCorrectsTheNumber() async throws {
        try await withDirectory { directory in
            let badge = Badge(directory: directory)
            let session = try Session(directory: directory, isPaused: true)
            let settings = try configuration(server: "http://127.0.0.1:1")
            try session.save(settings)
            let topic = settings.first.hash(of: Topic(name: "cron"))
            for id in ["read", "tapped", "late", "unread"] {
                _ = badge.receive(
                    payload(message: id, topic: topic), notificationID: sample(id).notificationID)
            }
            for id in ["read", "unread", "silent"] {
                session.receive(.message(sample(id)))
            }
            session.markRead("read")
            session.markRead("tapped")

            // "late" may still arrive, also if the connection was just made.
            #expect(badge.receive(from: session) == 3)
            session.receive(.online)
            #expect(badge.receive(from: session) == 3)
            session.receive(.caughtUp)
            #expect(badge.receive(from: session) == 2)
            // This one comes after the last sign of life. The connection may be dead since then.
            #expect(
                badge.receive(payload(message: "new", topic: topic), notificationID: "new") == 3)
            #expect(badge.receive(from: session) == 3)

            session.markAllRead()
            session.receive(.caughtUp)
            #expect(badge.receive(from: session) == 0)
        }
    }

    @MainActor
    @Test func lateMessageIsCountedUntilItsOwnServerHasSentEverything() async throws {
        try await withDirectory { directory in
            let badge = Badge(directory: directory)
            let session = try Session(directory: directory, isPaused: true)
            var settings = try configuration(server: "http://127.0.0.1:1")
            let other = try settings.add("http://localhost:1")
            try session.save(settings)
            for server in settings.servers {
                let topic = server.hash(of: server.topics[0])
                _ = badge.receive(payload(message: topic, topic: topic), notificationID: topic)
            }
            #expect(badge.receive(from: session) == 2)

            session.receive(.caughtUp, from: other)
            #expect(badge.receive(from: session) == 1)

            // Its message will never arrive.
            settings.first.topics = []
            try session.save(settings)
            #expect(badge.receive(from: session) == 0)
        }
    }

    /// The silent notification about a deletion is often faster than the app's own connection.
    @MainActor
    @Test func deletedMessageIsNotCountedAgain() async throws {
        try await withDirectory { directory in
            let badge = Badge(directory: directory)
            let session = try Session(directory: directory, isPaused: true)
            for id in ["deleted", "other"] {
                session.receive(.message(sample(id, time: .max - 10)))
            }
            #expect(badge.receive(from: session) == 2)

            let removal = [sample("deleted").notificationID: Int.max - 5]
            #expect(badge.receive(payload(removals: removal)) == 1)
            for _ in 1...2 {
                #expect(badge.receive(from: session) == 1)
            }

            var update = sample("update", time: .max - 1)
            update.sequenceID = "deleted"
            session.receive(.message(update))
            #expect(badge.receive(from: session) == 2)
        }
    }

    /// The silent notification can arrive while the extension is still fetching the message.
    @Test func messageThatWasDeletedBeforeItsNotificationIsNotCounted() async throws {
        try await withDirectory { directory in
            let badge = Badge(directory: directory)
            let (message, update) = (
                payload(message: "m1", time: 5), payload(message: "m2", time: 9)
            )
            #expect(!badge.isDone(message, notificationID: "n"))
            #expect(badge.receive(payload(removals: ["n": 7])) == 0)

            #expect(badge.receive(message, notificationID: "n") == 0)
            #expect(badge.isDone(message, notificationID: "n"))
            #expect(badge.receive(update, notificationID: "n") == 1)
            #expect(!badge.isDone(update, notificationID: "n"))
            #expect(!badge.isDone(message, notificationID: nil))
        }
    }

    /// Apple can deliver notifications late, for example if the Wi-Fi does not let them through.
    @MainActor
    @Test func messageThatWasReadBeforeItsNotificationIsNotCounted() async throws {
        try await withDirectory { directory in
            let badge = Badge(directory: directory)
            let session = try Session(directory: directory, isPaused: true)
            for id in ["read", "unread"] {
                session.receive(.message(sample(id)))
            }
            session.markRead("read")
            session.markRead("tapped")
            #expect(badge.receive(from: session) == 1)

            for id in ["read", "unread", "tapped"] {
                let late = payload(message: id, time: .max)
                #expect(badge.receive(late, notificationID: id) == 1)
                #expect(badge.isDone(late, notificationID: id) == (id != "unread"))
            }
            #expect(badge.receive(payload(message: "new"), notificationID: "new") == 2)
        }
    }

    @Test func listFromTheVersionBeforeIsKept() async throws {
        try await withDirectory { directory in
            let old = #"{"removed":{},"unread":{"m1":{"added":0,"notificationID":"n1","time":5}}}"#
            try Data(old.utf8).write(to: directory.appending(path: "unread.json"))

            let badge = Badge(directory: directory)
            #expect(badge.receive(payload(message: "m2"), notificationID: "n2") == 2)
        }
    }

    @Test func brokenListStartsOver() async throws {
        try await withDirectory { directory in
            let badge = Badge(directory: directory)
            try Data("{\"m1\":".utf8).write(to: directory.appending(path: "unread.json"))

            #expect(badge.receive(payload(message: "m2"), notificationID: "n2") == 1)
            #expect(badge.receive(payload()) == 1)
            #expect(Badge(directory: directory.appending(path: "gone")).receive(payload()) == nil)
        }
    }
}
