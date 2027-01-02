import BackgroundTasks
import Foundation
import Observation
import SysntfyCore
import UIKit
import UserNotifications

/// Connects the session, which has the messages, with the notifications of iOS.
@MainActor
@Observable
final class AppModel {
    /// The messages and settings. It only exists once the user opened the app.
    private(set) var session: Session?
    /// Why there is no session, if that failed.
    private(set) var failure: String?
    /// Whether the user allows notifications, or `nil` if iOS has not asked yet.
    private(set) var isAllowed: Bool?
    /// Why Apple gave no address for this phone, if that failed.
    var pushFailure: String?
    /// Tells the servers about this phone.
    let registration: PushRegistration
    /// Name of the task for ``sendDeletions()``, which is also in `App.plist`.
    static let deletionsTask = "\(Bundle.main.bundleIdentifier ?? "").deletions"

    private let directory = URL.applicationSupportDirectory.appending(path: "sysntfy")
    private var isActive = false
    private var deviceToken: Data?
    /// Tells iOS the number on the icon.
    private var badge: Task<Void, Never>?

    init() {
        #if targetEnvironment(simulator)
            // The simulator has no provisioning profile.
            let environment = PushEnvironment.development
        #else
            let environment = PushEnvironment(
                provisioningProfile: Bundle.main.url(
                    forResource: "embedded", withExtension: "mobileprovision"
                ).flatMap { try? Data(contentsOf: $0) })
        #endif
        registration = PushRegistration(
            directory: directory, environment: environment, version: AppVersion.current.number)
    }

    /// The app is on the screen: connect, and catch up.
    func enterForeground() {
        isActive = true
        if session == nil {
            open()
        }
        session?.resume()
        update()
        // The server does not know that these may be there.
        let leftovers = [NotificationID.removals, NotificationID.closed]
        Task { await UNUserNotificationCenter.current().remove(leftovers) }
    }

    /// The app is not on the screen anymore. iOS stops it soon, and would break the connection.
    func enterBackground() {
        isActive = false
        updateBadge()
        session?.pause()
        finishInBackground()
    }

    /// Ask iOS not to stop the app before everything is sent, if the user leaves it right after a
    /// change.
    private func finishInBackground() {
        runInBackground { [self] in
            await session?.finish()
            await registration.finish()
            await badge?.value
        }
    }

    /// Ask iOS not to stop the app before something is done. It is cancelled if it takes too long.
    private func runInBackground(_ operation: @escaping @MainActor () async -> Void) {
        var task = UIBackgroundTaskIdentifier.invalid
        func end() {
            planDeletions()
            UIApplication.shared.endBackgroundTask(task)
            task = .invalid
        }
        let work = Task {
            await operation()
            end()
        }
        task = UIApplication.shared.beginBackgroundTask { [self] in
            work.cancel()
            if !isActive {
                // iOS would break the connection of `sendDeletions()`.
                session?.pause(wasOnScreen: false)
            }
            end()
        }
    }

    /// Ask iOS to start the app later for ``sendDeletions()``, if a server could not be reached.
    private func planDeletions() {
        guard !isActive, session?.hasWaitingDeletions == true else { return }
        // Without the permission for this, they wait until the user opens the app.
        try? BGTaskScheduler.shared.submit(BGAppRefreshTaskRequest(identifier: Self.deletionsTask))
    }

    /// Connect in the background, and send the deletions that are still waiting. iOS decides when
    /// this happens, and cancels it after about 30 seconds.
    func sendDeletions() async {
        if session == nil {
            open()
        }
        guard let session, !isActive else { return }
        session.resume()
        while session.hasWaitingDeletions && !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(200))
        }
        // The user may have opened the app in the meantime.
        guard !isActive else { return }
        updateBadge()
        // If a server refused a deletion, the user has not seen that yet.
        session.pause(wasOnScreen: false)
        if !Task.isCancelled {
            // Notifications go away if their messages were read or deleted on another device.
            await session.finish()
        }
        planDeletions()
        await badge?.value
    }

    /// Show the number of unread messages on the icon.
    func updateBadge() {
        guard let session, let count = AppGroup.badge?.receive(from: session) else { return }
        badge = Task { try? await UNUserNotificationCenter.current().setBadgeCount(count) }
    }

    private func open() {
        guard let settings = AppGroup.settings else {
            failure = "The App Group is missing from the signature of the app."
            return
        }
        do {
            let session = try Session(
                directory: settings, history: directory, isPaused: true, hidesQuietMessages: false)
            session.onRemoval = { await UNUserNotificationCenter.current().remove($0) }
            session.loadHistory()
            self.session = session
            failure = nil
        } catch {
            failure = error.localizedDescription
        }
    }

    /// Apple told the app the address of this phone.
    func use(deviceToken: Data) {
        self.deviceToken = deviceToken
        pushFailure = nil
        update()
    }

    /// Ask for permission if there is a topic, and tell the servers about changes.
    func update() {
        guard isActive, let session else { return }
        if let settings = AppGroup.settings {
            // Without this copy, quiet hours only miss the time before the phone is unlocked.
            try? Silence(session.configuration).save(to: settings)
        }
        if deviceToken == nil {
            // Apple did not answer yet, or could not. The answer goes to the app delegate.
            UIApplication.shared.registerForRemoteNotifications()
        }
        if session.configuration.hasTopics {
            Task {
                isAllowed = try? await UNUserNotificationCenter.current()
                    .requestAuthorization(options: [.alert, .badge, .sound])
            }
        }
        if let deviceToken {
            registration.update(session.configuration, deviceToken: deviceToken)
        }
    }

    /// Wait a moment for a message, because its notification can be faster.
    ///
    /// - Returns: Whether it is here, or was and is already deleted
    func receives(message id: String?) async -> Bool {
        guard let session, let id else { return false }
        for _ in 1...10 {
            if session.hasReceived(id) { return true }
            try? await Task.sleep(for: .milliseconds(100))
        }
        return false
    }

    /// The user answered a question in its notification. ``finish()`` has to follow.
    ///
    /// - Returns: Why this failed, if it did
    func answer(_ payload: PushPayload, with answer: Answer) async -> AnswerError? {
        if session == nil {
            open()
        }
        guard let session else { return .notSent(failure ?? "") }
        let error = await session.answer(payload, with: answer)
        updateBadge()
        await badge?.value
        return error
    }

    /// The user deleted a message in its notification. This is sent in the background.
    ///
    /// - Parameters:
    ///   - payload: What the server added to the notification
    ///   - sequence: What the server needs to delete the message
    func delete(_ payload: PushPayload, sequence: String) {
        if session == nil {
            open()
        }
        session?.delete(payload, sequence: sequence)
        updateBadge()
        if isActive {
            finishInBackground()
        } else {
            runInBackground(sendDeletions)
        }
    }

    /// Wait until everything that the user did is sent, or has failed.
    func finish() async {
        await session?.finish()
    }

    /// The user tapped on a notification.
    ///
    /// - Parameters:
    ///   - id: Identifier of its message, if it has one
    ///   - link: What the message links to
    func open(message id: String?, link: URL?) {
        if let id {
            // A link leaves the app before it was on the screen.
            if session == nil {
                open()
            }
            session?.markRead(id)
            updateBadge()
        }
        if let link {
            UIApplication.shared.open(link)
        }
    }
}
