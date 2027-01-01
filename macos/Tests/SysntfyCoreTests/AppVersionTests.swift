import Testing

@testable import SysntfyCore

@Suite struct AppVersionTests {
    @Test func versionHasTheCommit() {
        let version = AppVersion([
            "CFBundleShortVersionString": "1.0.2", "GitCommit": "da859f2-dirty",
        ])

        #expect(version.number == "1.0.2")
        #expect("\(version)" == "1.0.2 (da859f2-dirty)")
        #expect("\(AppVersion([:]))" == " (unknown)")
    }
}
