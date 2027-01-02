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
            form.servers[0].address = second
            form.servers[0].saveServer()
            #expect(session.configuration.first.address == second)
            #expect(session.configuration.first.tokenText == "")
            #expect(form.servers[0].token == "")
            // The user has to know about it, but not twice.
            #expect(form.servers[0].serverError?.contains("token") == true)
            #expect(form.finish())

            form.servers[0].token = "tk_second"
            form.servers[0].saveServer()
            #expect(session.configuration.first.tokenText == "tk_second")

            (form.servers[0].address, form.servers[0].token) = (first, "tk_first")
            form.servers[0].saveServer()
            #expect(session.configuration.first.address == first)
            #expect(session.configuration.first.tokenText == "tk_first")
            #expect(form.servers[0].serverError == nil)
        }
    }

    @Test func refusedAddressIsExplainedAndNothingIsLost() async throws {
        try await withForm { form, session in
            (form.servers[0].address, form.servers[0].token) = ("127.0.0.1", "tk_new")
            #expect(!form.finish())
            #expect(form.servers[0].serverError != nil)
            #expect(form.servers[0].token == "tk_new")
            #expect(session.configuration.first.address == first)

            form.servers[0].address = first + "/"
            #expect(form.finish())
            #expect(form.servers[0].address == first)
            #expect(session.configuration.first.tokenText == "tk_new")
        }
    }

    @Test func topicThatWasOnlyTypedIsAddedAtTheEnd() async throws {
        try await withForm { form, session in
            form.servers[0].newTopic = "not a/topic"
            #expect(!form.finish())
            form.servers[0].newTopic = "builds"
            #expect(form.finish())
            #expect(session.configuration.first.topics.map(\.name) == ["cron", "builds"])
            #expect(form.servers[0].newTopic == "")
        }
    }

    @Test func anotherServerIsSavedOnceItsAddressIsAccepted() async throws {
        try await withForm { form, session in
            let id = form.addServer()
            let server = try #require(form.servers.last)
            #expect(server.id == id && server.address == "" && server.isNew)
            #expect(form.titles(of: server) == ("New Server", "Topics"))

            // Nothing was typed yet.
            form.saveServer(id)
            #expect(form.finish())
            #expect(session.configuration.servers.count == 1)

            server.newTopic = "builds"
            server.addTopic()
            #expect(server.serverError != nil && server.newTopic == "builds")
            server.address = first
            #expect(!form.finish())
            #expect(server.serverError == "This server is already in the settings.")

            (server.address, server.token) = (second, "tk_second")
            #expect(form.finish())
            #expect(form.servers.map(\.serverError) == [nil, nil])
            #expect(session.configuration.servers.map(\.address) == [first, second])
            #expect(session.configuration.servers.map(\.tokenText) == ["tk_first", "tk_second"])
            #expect(server.topics.map(\.topic.name) == ["builds"])
            server.newTopic = "cron"
            server.addTopic()
            #expect(Set(form.servers.flatMap(\.topics).map(\.id)).count == 3)
            #expect(form.titles(of: server) == ("localhost:1", "Topics on localhost:1"))
        }
    }

    @Test func allButTheLastServerCanBeRemoved() async throws {
        try await withForm { form, session in
            let server = form.servers[0]
            #expect(form.titles(of: server) == ("Server", "Topics"))
            #expect(!form.canRemove(server))

            // One that is not saved does not count.
            let id = form.addServer()
            #expect(!form.canRemove(server) && form.canRemove(form.servers[1]))
            form.servers[1].address = second
            form.saveServer(id)
            #expect(form.canRemove(server))

            form.remove(server)
            #expect(form.servers.map(\.id) == [id])
            #expect(session.configuration.servers.map(\.address) == [second])

            _ = form.addServer()
            form.remove(form.servers[1])
            #expect(form.servers.map(\.id) == [id])
        }
    }

    /// Closing the window explains a problem once, and then drops what was typed.
    @Test func everyProblemIsExplainedOnce() async throws {
        try await withForm { form, _ in
            form.servers[0].address = "a"
            #expect(!form.saveServers())
            _ = form.addServer()
            form.servers[1].address = "b"
            #expect(!form.saveServers())
            #expect(form.saveServers())
        }
    }
}
