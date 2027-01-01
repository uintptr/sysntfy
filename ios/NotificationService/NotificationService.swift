import OSLog
import SysntfyCore
import UserNotifications

/// iOS starts this for every notification from the server, before it is shown, even if the app is
/// not running. It has about 30 seconds to get the text, which Apple does not have.
final class NotificationService: UNNotificationServiceExtension {
    private static let logger = Logger(subsystem: "sysntfy", category: "extension")
    private var notification: PendingNotification?

    override func didReceive(
        _ request: UNNotificationRequest,
        withContentHandler show: @escaping (UNNotificationContent) -> Void
    ) {
        let (id, payload) = (request.identifier, PushPayload(request.content.userInfo))
        let configuration = AppGroup.settings.flatMap { try? Configuration.load(from: $0) }
        let silence =
            configuration.map(Silence.init)
            ?? AppGroup.settings.flatMap { try? Silence.load(from: $0) }
        let topic = configuration?.topic(of: payload)
        // Without this, there would be no hint why all notifications are without text.
        let problem = """
            New message, but not from a topic in the settings of sysntfy. Is the server address there \
            the same as its “base-url”?
            """
        // The app ignores messages of a topic that is turned off.
        let notificationID = topic?.isEnabled == true ? id : nil
        let notification = PendingNotification(
            request.content, topic: topic?.name,
            problem: configuration != nil && topic == nil && !payload.isOnlyRemoval ? problem : nil,
            isQuiet: silence?.isQuiet(payload) ?? false,
            count: {
                let badge = AppGroup.badge
                let count = badge?.receive(payload, notificationID: notificationID)
                let isDone = badge?.isDone(payload, notificationID: notificationID) == true
                return (count, isDone || payload.isOnlyRemoval)
            },
            show: show)
        self.notification = notification

        Task {
            // At the same time, so that removing does not delay the new notification.
            async let isRemoved = UNUserNotificationCenter.current().remove(payload.removals)
            var message: Message?
            do {
                message = try await configuration?.message(for: payload)
                Self.logger.info("message found: \(message != nil)")
            } catch {
                Self.logger.error("no message: \(error.localizedDescription)")
            }
            var category: String?
            if let question = message?.question, question.isOpen(at: .now) {
                category = await QuestionCategories.add(question)
            }
            if payload.isOnlyRemoval {
                // If iOS stopped the extension too early, there is still an older one.
                await UNUserNotificationCenter.current().remove([id])
            }
            // iOS may stop the extension as soon as the notification is shown.
            let (count, isDone) = (payload.removals.count, await isRemoved)
            Self.logger.info("removed \(count) notifications: \(isDone)")
            if notification.finish(with: message, category: category) {
                // The extension cannot hold a notification back, only take it away afterwards. If
                // iOS stops it before that, the notification stays, but without a sound.
                await UNUserNotificationCenter.current().removeOnceShown(id)
            }
        }
    }

    /// The time is over.
    override func serviceExtensionTimeWillExpire() {
        notification?.finish(with: nil)
    }
}

/// A notification that is not shown yet.
private final class PendingNotification: Sendable {
    private struct State {
        let content: UNMutableNotificationContent
        let count: () -> (number: Int?, isDone: Bool)
        let show: (UNNotificationContent) -> Void
    }

    /// `nil` once it is shown, which must happen exactly once. The lock is needed because
    /// iOS can say that the time is over at the same moment as the message arrives.
    private let state: OSAllocatedUnfairLock<State?>

    /// - Parameters:
    ///   - content: The notification as the server sent it
    ///   - topic: Name of its topic, if it is known
    ///   - problem: What to show instead of "New message", if something is wrong
    ///   - isQuiet: Whether its topic has quiet hours now
    ///   - count: Counts the message. Returns the number for the icon, and whether the message was
    ///     already read or deleted
    ///   - show: Tells iOS to show it
    init(
        _ content: UNNotificationContent, topic: String?, problem: String?, isQuiet: Bool,
        count: @escaping () -> (number: Int?, isDone: Bool),
        show: @escaping (UNNotificationContent) -> Void
    ) {
        let copy =
            content.mutableCopy() as? UNMutableNotificationContent
            ?? UNMutableNotificationContent()
        copy.title = topic ?? ""
        copy.body = problem ?? content.body
        if isQuiet {
            Self.silence(copy)
        }
        state = OSAllocatedUnfairLock(
            uncheckedState: State(content: copy, count: count, show: show))
    }

    /// Let it wait in the Notification Center, without a sound or lighting up the screen.
    private static func silence(_ content: UNMutableNotificationContent) {
        content.sound = nil
        content.interruptionLevel = .passive
    }

    /// Show the message, or else what is known without it.
    ///
    /// - Parameters:
    ///   - message: The message
    ///   - category: Decides which buttons the notification has
    /// - Returns: Whether it has to go away again. Its message was already read or deleted, or it
    ///   is not about a message
    @discardableResult
    func finish(with message: Message?, category: String? = nil) -> Bool {
        let state = state.withLockUnchecked { state in
            defer { state = nil }
            return state
        }
        guard let state else { return false }
        if let message {
            let (emoji, title) = message.heading
            state.content.title = [emoji, title].compactMap(\.self).joined(separator: " ")
            state.content.body = message.text
            state.content.categoryIdentifier = category ?? ""
            state.content.userInfo[NotificationKey.link] = message.link?.absoluteString
        }
        // Only now, because another notification may have been faster.
        let (number, isDone) = state.count()
        state.content.badge = number.map { $0 as NSNumber }
        if isDone {
            Self.silence(state.content)
        }
        state.show(state.content)
        return isDone
    }
}
