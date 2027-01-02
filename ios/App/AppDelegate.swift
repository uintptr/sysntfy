import OSLog
import SysntfyCore
import UIKit
import UserNotifications

/// What iOS tells the app about notifications.
///
/// iOS also starts the app in the background, when the user answers a question in a notification, or
/// deletes its message. Nothing is on the screen then, and the app only sends that.
@MainActor
final class AppDelegate: NSObject, UIApplicationDelegate {
    let model = AppModel()
    private static let logger = Logger(subsystem: "sysntfy", category: "app")

    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        UNUserNotificationCenter.current().delegate = self
        // Apple can change the address of the phone at any time, so ask at every start.
        application.registerForRemoteNotifications()
        return true
    }

    func application(
        _ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data
    ) {
        model.use(deviceToken: token)
    }

    func application(
        _ application: UIApplication,
        didFailToRegisterForRemoteNotificationsWithError error: any Error
    ) {
        Self.logger.error("no device token: \(error.localizedDescription)")
        model.pushFailure = error.localizedDescription
    }
}

// `@preconcurrency`: iOS calls these on the main thread, but does not declare that. Swift checks it
// whenever one of them is called.
extension AppDelegate: @preconcurrency UNUserNotificationCenterDelegate {
    /// A notification arrived while the app is on the screen. It is only shown if the message does
    /// not show up in the list, for example because the phone just left the Wi-Fi.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler show: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        let content = notification.request.content
        let payload = PushPayload(content.userInfo)
        let isQuiet = content.interruptionLevel == .passive
        Task {
            if payload.isOnlyRemoval { return show([]) }
            // One from ``showAgain(_:because:)``, which the list does not replace.
            let isOurs = !(notification.request.trigger is UNPushNotificationTrigger)
            if isOurs { return show([.banner, .list, .sound]) }
            let isListed = await model.receives(message: payload.messageID)
            show(isListed ? [] : isQuiet ? [.list] : [.banner, .list, .sound])
        }
    }

    /// The user tapped on a notification, or on one of its buttons.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler done: @escaping () -> Void
    ) {
        let request = response.notification.request
        let payload = PushPayload(request.content.userInfo)
        // iOS opens the app, and the question is in the list.
        if response.opensQuestion { return done() }
        if response.deletes {
            if let sequence = request.content.userInfo[NotificationKey.sequence] as? String {
                model.delete(payload, sequence: sequence)
            }
            return done()
        }
        guard let answer = Answer(response) else {
            let link = request.content.userInfo[NotificationKey.link] as? String
            model.open(message: payload.messageID, link: link.flatMap { URL(string: $0) })
            return done()
        }
        Task {
            if let error = await model.answer(payload, with: answer) {
                // Somebody else may have answered while this was trying, or the time was over.
                let isDone = AppGroup.badge?.isDone(payload, notificationID: request.identifier)
                await showAgain(
                    request, because: error.canRetry && isDone == true ? .closed : error)
            }
            // Last, because it can take longer than iOS waits, if a deletion is tried again.
            await model.finish()
            // iOS may stop the app after this.
            done()
        }
    }

    /// iOS took the notification away when the user answered. If the answer did not count, show it
    /// again with the reason, and with the buttons if trying once more can help.
    private func showAgain(_ request: UNNotificationRequest, because error: AnswerError) async {
        let old = request.content
        // Not a copy: if the notification has the icon of its message, iOS leaves out the subtitle.
        // Without the number for the app's icon, which is from when the message arrived.
        let content = UNMutableNotificationContent()
        content.title = old.title
        content.subtitle = error.localizedDescription
        content.body = old.body
        content.sound = old.sound
        content.interruptionLevel = old.interruptionLevel
        content.relevanceScore = old.relevanceScore
        content.threadIdentifier = old.threadIdentifier
        content.userInfo = old.userInfo
        var identifier = request.identifier
        if error.canRetry {
            content.categoryIdentifier = old.categoryIdentifier
        } else {
            // The server is about to take the notification of the question away.
            identifier = NotificationID.closed
        }
        try? await UNUserNotificationCenter.current().add(
            UNNotificationRequest(identifier: identifier, content: content, trigger: nil))
    }
}
