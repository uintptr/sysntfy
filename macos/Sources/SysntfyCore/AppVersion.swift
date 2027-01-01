import Foundation

/// Which version of an app is running.
public struct AppVersion: Equatable, Sendable, CustomStringConvertible {
    /// The version in `Cargo.toml`, such as "1.0.2".
    public let number: String
    /// The commit that the app was built from. It ends with "-dirty" if there were changes that
    /// were not committed.
    let commit: String

    /// The app that is asking.
    public static let current = AppVersion(Bundle.main.infoDictionary ?? [:])

    /// - Parameter info: The `Info.plist` of the app, where the build scripts put this
    init(_ info: [String: Any]) {
        number = info["CFBundleShortVersionString"] as? String ?? ""
        commit = info["GitCommit"] as? String ?? "unknown"
    }

    /// Both, such as "1.0.2 (da859f2)".
    public var description: String {
        "\(number) (\(commit))"
    }
}
