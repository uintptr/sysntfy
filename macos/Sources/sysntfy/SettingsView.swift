import SwiftUI
import SysntfyCore
import SysntfyViews

/// The settings window. Every change is saved and used right away.
struct SettingsView: View {
    private enum Field: Hashable {
        case address(Server.ID)
        case token(Server.ID)

        var server: Server.ID {
            switch self {
            case .address(let id), .token(let id): id
            }
        }
    }

    let form: SettingsForm
    @State private var login = LoginItem()
    @FocusState private var focus: Field?

    var body: some View {
        // Leave room for the title bar.
        FittingHeight(max: (NSScreen.main?.visibleFrame.height ?? 800) - 40) { sections }
            .frame(width: 580)
            .topicIcons(for: form)
            // Leaving both fields of a server is enough to save them, as in the settings of macOS.
            // Only together, because a new token may be for the address that is typed next, and must
            // not be sent to the old one.
            .onChange(of: focus) { old, new in
                if let old, old.server != new?.server { form.saveServer(old.server) }
            }
    }

    private var sections: some View {
        Form {
            ForEach(form.servers) { server in
                self.server(server)
                topics(of: server)
            }
            Section {
                Button("Add Server") { focus = .address(form.addServer()) }
            }
            Section("General") {
                Toggle("Open at login", isOn: $login.isEnabled)
                message(login.error)
                LabeledContent("Version", value: "\(AppVersion.current)")
            }
        }
        .formStyle(.grouped)
    }

    private func server(_ server: ServerForm) -> some View {
        // Lets text fields change the form.
        @Bindable var server = server
        return Section(form.titles(of: server).server) {
            TextField("Address", text: $server.address, prompt: Text(verbatim: "https://ntfy.sh"))
                .focused($focus, equals: .address(server.id))
                .onSubmit(server.saveServer)
            SecureField("Access token", text: $server.token, prompt: Text("Optional"))
                .focused($focus, equals: .token(server.id))
                // Not saved yet, because the address may have to change first.
                .onSubmit { focus = .address(server.id) }
            message(server.serverError)
            if form.canRemove(server) {
                RemoveServerButton(form: form, server: server)
            }
        }
    }

    private func topics(of server: ServerForm) -> some View {
        @Bindable var server = server
        return Section {
            ForEach(server.topics) { TopicRow($0, of: server) }
            HStack {
                TextField("New topic", text: $server.newTopic, prompt: Text("Add a topic"))
                    .labelsHidden()
                    .onSubmit(server.addTopic)
                Button("Add", action: server.addTopic).disabled(server.newTopic.isEmpty)
            }
            message(server.topicError)
        } header: {
            Text(form.titles(of: server).topics)
        } footer: {
            if server.id == form.servers.last?.id {
                Text(
                    """
                    Turn a topic off to ignore its new messages for now. The moon sets quiet hours: \
                    new messages stay hidden until they end, except for high-priority ones.\
                    \(form.hasTopicIcons ? pictureHint : "")
                    """
                )
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }

    private let pictureHint = """
         Right-click the picture of a topic to change it for everyone who uses the server.
        """

    @ViewBuilder private func message(_ error: String?) -> some View {
        if let error {
            Text(error).foregroundStyle(.red)
        }
    }
}
