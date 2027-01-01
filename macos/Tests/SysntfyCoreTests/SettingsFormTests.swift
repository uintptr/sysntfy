import Foundation
import SysntfyViews
import Testing

@testable import SysntfyCore

@MainActor
@Suite struct SettingsFormTests {
    /// Nothing listens at these addresses.
    private let first = "http://127.0.0.1:1"
    private let second = "http://localhost:1"

    private func withForm(_ test: (SettingsForm, Session) throws -> Void) async throws {
        try await withDirectory { directory in
            let session = try Session(directory: directory, isPaused: true)
            try session.save(configuration(server: first, token: "tk_first"))
            try test(SettingsForm(session: session), session)
        }
    }

    @Test func tokenIsNotSentToANewServer() async throws {
        try await withForm { form, session in
            form.server = second
            form.saveServer()
            #expect(session.configuration.server == second)
            #expect(session.configuration.tokenText == "")
            #expect(form.token == "")
            // The user has to know about it, but not twice.
            #expect(form.serverError?.contains("token") == true)
            #expect(form.finish())

            form.token = "tk_second"
            form.saveServer()
            #expect(session.configuration.tokenText == "tk_second")

            (form.server, form.token) = (first, "tk_first")
            form.saveServer()
            #expect(session.configuration.server == first)
            #expect(session.configuration.tokenText == "tk_first")
            #expect(form.serverError == nil)
        }
    }

    @Test func refusedAddressIsExplainedAndNothingIsLost() async throws {
        try await withForm { form, session in
            (form.server, form.token) = ("127.0.0.1", "tk_new")
            #expect(!form.finish())
            #expect(form.serverError != nil)
            #expect(form.token == "tk_new")
            #expect(session.configuration.server == first)

            form.server = first + "/"
            #expect(form.finish())
            #expect(form.server == first)
            #expect(session.configuration.tokenText == "tk_new")
        }
    }

    @Test func topicThatWasOnlyTypedIsAddedAtTheEnd() async throws {
        try await withForm { form, session in
            form.newTopic = "not a/topic"
            #expect(!form.finish())
            form.newTopic = "builds"
            #expect(form.finish())
            #expect(session.configuration.topics.map(\.name) == ["cron", "builds"])
            #expect(form.newTopic == "")
        }
    }
}
