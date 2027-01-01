import OSLog
import SysntfyCore
import UIKit
import UserNotifications

/// What iOS tells the app about notifications.
///
/// iOS also starts the app in the background for this. Nothing is on the screen then, and the app
/// does not connect to the server.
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

    /// A silent notification, which says that messages were deleted.
    func application(
        _ application: UIApplication, didReceiveRemoteNotification content: [AnyHashable: Any]
    ) async -> UIBackgroundFetchResult {
        let payload = PushPayload(content)
        let removals = payload.removals
        let isRemoved = await UNUserNotificationCenter.current().remove(removals)
        if let count = AppGroup.badge?.receive(payload) {
            try? await UNUserNotificationCenter.current().setBadgeCount(count)
        }
        Self.logger.info("removed \(removals.count) notifications silently: \(isRemoved)")
        return isRemoved ? .newData : .failed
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
        let id = PushPayload(content.userInfo).messageID
        let isQuiet = content.interruptionLevel == .passive
        Task {
            let isListed = await model.receives(message: id)
            show(isListed ? [] : isQuiet ? [.list] : [.banner, .list, .sound])
        }
    }

    /// The user tapped on a notification.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler done: @escaping () -> Void
    ) {
        let content = response.notification.request.content.userInfo
        model.open(
            message: PushPayload(content).messageID,
            link: (content[NotificationKey.link] as? String).flatMap { URL(string: $0) })
        done()
    }
}
