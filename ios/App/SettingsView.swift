import SwiftUI
import SysntfyCore
import SysntfyViews

/// The settings. Every change is saved and used right away.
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

    let model: AppModel
    let session: Session
    // `@State` keeps the form, and what the user typed, while this screen is open.
    @State private var form: SettingsForm
    @FocusState private var focus: Field?
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL

    init(model: AppModel, session: Session) {
        self.model = model
        self.session = session
        form = SettingsForm(session: session)
    }

    var body: some View {
        NavigationStack {
            Form {
                ForEach(form.servers) { server in
                    self.server(server)
                    topics(of: server)
                }
                Section {
                    Button("Add Server") { focus = .address(form.addServer()) }
                }
                notifications
                Section {
                    LabeledContent("Version", value: "\(AppVersion.current)")
                    NavigationLink("Licenses") { LicensesView() }
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if form.hasError {
                    // Everything else is already saved, so this only drops what was refused.
                    ToolbarItem(placement: .cancellationAction) {
                        Button("Cancel") { dismiss() }
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") {
                        if form.finish() { dismiss() }
                    }
                }
            }
        }
        // Leaving both fields of a server is enough to save them. Only together, because a new token
        // may be for the address that is typed next, and must not be sent to the old one.
        .onChange(of: focus) { old, new in
            if let old, old.server != new?.server { form.saveServer(old.server) }
        }
        .topicIcons(for: form)
        // Swiping this screen away would not show why something was refused.
        .interactiveDismissDisabled()
    }

    private func server(_ server: ServerForm) -> some View {
        // Lets text fields change the form.
        @Bindable var server = server
        return Section {
            DisclosureGroup(isExpanded: $server.isOpen) {
                TextField(
                    "Address", text: $server.address, prompt: Text(verbatim: "https://ntfy.sh")
                )
                .keyboardType(.URL)
                .plainText()
                .focused($focus, equals: .address(server.id))
                .onSubmit(server.saveServer)
                SecureField("Access token (optional)", text: $server.token)
                    .focused($focus, equals: .token(server.id))
                    // Not saved yet, because the address may have to change first.
                    .onSubmit { focus = .address(server.id) }
                if form.canRemove(server) {
                    RemoveServerButton(form: form, server: server)
                }
            } label: {
                if server.isNew {
                    Text("New Server")
                } else {
                    LabeledContent("Server", value: server.name)
                }
            }
            // Outside of the group, so that a problem is never hidden.
            message(server.serverError)
            if case .offline(let reason) = session.statuses[server.id] {
                message(
                    """
                    Cannot connect. \(reason) If the server is in your home network, also check \
                    “Local Network” in the settings of iOS.
                    """)
            }
        }
    }

    private func topics(of server: ServerForm) -> some View {
        @Bindable var server = server
        return Section {
            ForEach(server.topics) { TopicRow($0, of: server) }
            HStack {
                TextField("Add a topic", text: $server.newTopic)
                    .plainText()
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
                    notifications then arrive without a sound, and do not light up the screen, \
                    except for high-priority ones. Swipe a topic to the left to remove it.\
                    \(form.hasTopicIcons ? pictureHint : "")
                    """)
            }
        }
    }

    private let pictureHint = """
         Hold the picture of a topic to change it for everyone who uses the server.
        """

    private var notifications: some View {
        Section("Notifications") {
            if model.isAllowed == false {
                message("iOS does not allow sysntfy to show notifications.")
                Button("Open Settings") {
                    if let url = URL(string: UIApplication.openNotificationSettingsURLString) {
                        openURL(url)
                    }
                }
            }
            if let failure = model.pushFailure {
                message("Apple does not know this iPhone. \(failure)")
                Button("Try Again", action: model.update)
            } else {
                let servers = session.configuration.servers
                ForEach(servers) { server in
                    status(of: server, label: servers.count > 1 ? server.name : "Status")
                }
            }
        }
    }

    @ViewBuilder private func status(of server: Server, label: String) -> some View {
        switch model.registration.status(of: server.id) {
        case .unknown: LabeledContent(label, value: "Not set up")
        case .registering: LabeledContent(label, value: "Setting up…")
        case .registered: LabeledContent(label, value: "On")
        case .unsupported:
            LabeledContent(label, value: "Only in the app")
            Text(
                """
                This server is not set up to send notifications to iPhones. Its messages show up \
                when you open sysntfy.
                """
            )
            .font(.subheadline)
            .foregroundStyle(.secondary)
        case .failed(let reason):
            LabeledContent(label, value: "Failed")
            message(reason)
            Button("Try Again", action: model.update)
        }
    }

    @ViewBuilder private func message(_ error: String?) -> some View {
        if let error {
            Text(error).foregroundStyle(.red)
        }
    }
}

extension View {
    /// Keep iOS from changing what is typed, because it is not a sentence.
    fileprivate func plainText() -> some View {
        textInputAutocapitalization(.never).autocorrectionDisabled()
    }
}

/// The licenses of the icon and of the list of emoji.
private struct LicensesView: View {
    var body: some View {
        List {
            ForEach(["ntfy", "emojis"], id: \.self) { name in
                Section(name) { Text(text(of: name)).font(.caption) }
            }
        }
        .navigationTitle("Licenses")
    }

    private func text(of name: String) -> String {
        Bundle.main.url(forResource: "\(name)-LICENSE", withExtension: nil)
            .flatMap { try? String(contentsOf: $0, encoding: .utf8) } ?? ""
    }
}
