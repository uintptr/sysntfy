import Foundation
import SysntfyCore

/// The folder that the app shares with its extension, which cannot see the files of the app.
enum AppGroup {
    /// Where the settings are, or `nil` if the app was signed without the App Group.
    static var settings: URL? {
        guard let group = Bundle.main.object(forInfoDictionaryKey: "AppGroup") as? String else {
            return nil
        }
        return FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)?
            .appending(path: "Library/Application Support/sysntfy")
    }

    /// The number on the icon of the app, or `nil` without the App Group.
    static var badge: Badge? {
        settings.map(Badge.init(directory:))
    }
}
