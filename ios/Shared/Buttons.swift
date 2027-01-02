import SysntfyCore
import UserNotifications

// The buttons under a notification, which iOS shows after a long press. It takes them from a
// "category", which has to be known before the notification is shown. So each set of choices of a
// question gets a category of its own.

private enum ActionID {
    /// The choice follows.
    static let choice = "choice:"
    static let text = "text"
    /// iOS has no buttons to pick several choices, so this opens the app.
    static let several = "several"
    static let delete = "delete"
}

extension Answer {
    /// What the user answered in a notification, or `nil` if the notification was only opened.
    init?(_ response: UNNotificationResponse) {
        if let response = response as? UNTextInputNotificationResponse {
            self.init(text: response.userText)
        } else if response.actionIdentifier.hasPrefix(ActionID.choice) {
            self.init(choices: [String(response.actionIdentifier.dropFirst(ActionID.choice.count))])
        } else {
            return nil
        }
    }
}

extension UNNotificationResponse {
    /// Whether the user wants to answer in the app.
    var opensQuestion: Bool { actionIdentifier == ActionID.several }
    /// Whether the user wants to delete the message.
    var deletes: Bool { actionIdentifier == ActionID.delete }
}

/// The categories that iOS knows.
@MainActor
enum NotificationCategories {
    /// iOS does not show more buttons than this.
    private static let buttonLimit = 10
    /// Above this, the ones that no notification uses anymore are forgotten.
    private static let limit = 50
    /// The last ones that were needed. iOS may not show their notifications yet.
    private static var recent: [String] = []
    private static var last: Task<Void, Never>?

    /// Tell iOS about the buttons of a message.
    ///
    /// - Parameter question: The question that the message asks, if it can still be answered
    /// - Returns: What to use as the category of the notification
    static func add(for question: Question?) async -> String {
        let category = category(for: question)
        let identifier = category.identifier
        recent = recent.suffix(limit / 2) + [identifier]
        // One after the other, since iOS can only replace all categories at once.
        let task = Task { [last] in
            await last?.value
            await add(category)
        }
        last = task
        await task.value
        return identifier
    }

    private static func category(for question: Question?) -> UNNotificationCategory {
        var actions = question.map(answers) ?? []
        if actions.count < buttonLimit {
            actions.append(
                .init(
                    identifier: ActionID.delete, title: "Delete",
                    options: [.authenticationRequired, .destructive],
                    icon: .init(systemImageName: "trash")))
        }
        // The same buttons always have the same name.
        let name = actions.map { "\($0.identifier)\n\($0.title)" }.joined(separator: "\n")
        return UNNotificationCategory(identifier: name, actions: actions, intentIdentifiers: [])
    }

    private static func answers(to question: Question) -> [UNNotificationAction] {
        // Nobody can answer on a phone that is locked.
        let options: UNNotificationActionOptions = .authenticationRequired
        var actions: [UNNotificationAction] =
            question.allowsSeveral
            ? [.init(identifier: ActionID.several, title: "Choose…", options: .foreground)]
            : question.choices.map {
                .init(identifier: ActionID.choice + $0, title: $0, options: options)
            }
        if question.allowsText && !question.allowsSeveral {
            actions.append(
                UNTextInputNotificationAction(
                    identifier: ActionID.text,
                    title: question.choices.isEmpty ? "Answer…" : "Other…", options: options,
                    textInputButtonTitle: "Send", textInputPlaceholder: "Answer"))
        }
        return actions
    }

    private static func add(_ category: UNNotificationCategory) async {
        let center = UNUserNotificationCenter.current()
        var categories = await center.notificationCategories()
        guard !categories.contains(where: { $0.identifier == category.identifier }) else { return }
        if categories.count >= limit {
            let used = await usedCategories().union(recent)
            categories = categories.filter { used.contains($0.identifier) }
        }
        center.setNotificationCategories(categories.union([category]))
        // This only returns once iOS has them, or else the first notification has no buttons.
        _ = await center.notificationCategories()
    }

    private static func usedCategories() async -> Set<String> {
        await withCheckedContinuation { result in
            UNUserNotificationCenter.current().getDeliveredNotifications { notifications in
                result.resume(
                    returning: Set(notifications.map(\.request.content.categoryIdentifier)))
            }
        }
    }
}
