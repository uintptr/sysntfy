import SysntfyCore
import UserNotifications

extension UNUserNotificationCenter {
    /// The notifications on the screen, by identifier, with the publication time of their message.
    /// It is 0 if that is unknown.
    private func deliveredTimes() async -> [String: Int] {
        await withCheckedContinuation { result in
            getDeliveredNotifications { notifications in
                let times = notifications.map {
                    ($0.request.identifier, PushPayload($0.request.content.userInfo).time)
                }
                result.resume(returning: Dictionary(times, uniquingKeysWith: max))
            }
        }
    }

    /// Take the notifications of messages off the screen, except ones about a newer message, and
    /// wait until they are gone, for up to two seconds.
    ///
    /// iOS removes them in the background. If the app or the extension is stopped before that is
    /// done, they stay.
    ///
    /// - Returns: Whether they are all gone
    @discardableResult
    func remove(_ removals: [Removal]) async -> Bool {
        let identifiers = Removal.identifiers(for: removals, onScreen: await deliveredTimes())
        guard !identifiers.isEmpty else { return true }
        return await remove(identifiers)
    }

    /// Wait until iOS shows a notification, and take it away again.
    func removeOnceShown(_ identifier: String) async {
        if await wait(until: { $0[identifier] != nil }) {
            _ = await remove([identifier])
        }
    }

    /// Take notifications off the screen, and wait until they are gone, for up to two seconds.
    ///
    /// - Returns: Whether they are all gone
    @discardableResult
    func remove(_ identifiers: [String]) async -> Bool {
        removeDeliveredNotifications(withIdentifiers: identifiers)
        return await wait { times in identifiers.allSatisfy { times[$0] == nil } }
    }

    /// Look at the notifications on the screen until they are as expected, for up to two seconds.
    private func wait(until isDone: ([String: Int]) -> Bool) async -> Bool {
        for _ in 1...20 {
            if isDone(await deliveredTimes()) { return true }
            try? await Task.sleep(for: .milliseconds(100))
        }
        return false
    }
}

/// What the extension leaves in a notification for the app, next to what the server sent.
enum NotificationKey {
    /// Address that a tap opens.
    static let link = "link"
    /// What the server needs to delete the message.
    static let sequence = "sequence"
}

/// Identifiers of notifications that are not about a new message. A new one replaces the last one.
enum NotificationID {
    /// From the server, to say which others have to go away.
    static let removals = "removals"
    /// From the app, to say that a question could not be answered anymore.
    static let closed = "closed"
}
