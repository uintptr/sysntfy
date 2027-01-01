import SwiftUI
import SysntfyCore
import SysntfyViews

/// The settings. Every change is saved and used right away.
struct SettingsView: View {
    private enum Field {
        case server
        case token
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
                server
                topics
                notifications
                Section {
                    LabeledContent("Version", value: "\(AppVersion.current)")
                    NavigationLink("Licenses") { LicensesView() }
                }
            }
            .navigationTitle("Settings")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if form.serverError != nil || form.topicError != nil {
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
        // Leaving both fields is enough to save them. Only together, because a new token may be for
        // the address that is typed next, and must not be sent to the old one.
        .onChange(of: focus) {
            if focus == nil { form.saveServer() }
        }
        // Swiping this screen away would not show why something was refused.
        .interactiveDismissDisabled()
    }

    private var server: some View {
        Section("Server") {
            TextField("Address", text: $form.server, prompt: Text(verbatim: "https://ntfy.sh"))
                .keyboardType(.URL)
                .plainText()
                .focused($focus, equals: .server)
                .onSubmit(form.saveServer)
            SecureField("Access token (optional)", text: $form.token)
                .focused($focus, equals: .token)
                // Not saved yet, because the address may have to change first.
                .onSubmit { focus = .server }
            message(form.serverError)
            if case .offline(let reason) = session.status {
                message(
                    """
                    Cannot connect. \(reason) If the server is in your home network, also check \
                    “Local Network” in the settings of iOS.
                    """)
            }
        }
    }

    private var topics: some View {
        Section {
            ForEach(form.topics) { topic in
                NavigationLink {
                    TopicView(
                        topic: Binding(get: { topic }, set: form.update),
                        remove: { form.remove(topic) })
                } label: {
                    label(of: topic)
                }
                .swipeActions {
                    Button("Remove", role: .destructive) { form.remove(topic) }
                }
            }
            HStack {
                TextField("Add a topic", text: $form.newTopic)
                    .plainText()
                    .onSubmit(form.addTopic)
                Button("Add", action: form.addTopic).disabled(form.newTopic.isEmpty)
            }
            message(form.topicError)
        } header: {
            Text("Topics")
        } footer: {
            Text("Tap a topic to set quiet hours, or to turn it off for now.")
        }
    }

    private func label(of topic: Topic) -> some View {
        HStack {
            TopicTile(topic: topic.name, size: 28).opacity(topic.isEnabled ? 1 : 0.4)
            Text(topic.name)
            Spacer()
            if !topic.isEnabled {
                Text("Off").foregroundStyle(.secondary)
            } else if topic.quietHours.isEnabled {
                Image(systemName: "moon.fill")
                    .foregroundStyle(.secondary)
                    .accessibilityLabel("Has quiet hours")
            }
        }
    }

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
                switch model.registration.status {
                case .unknown: LabeledContent("Status", value: "Not set up")
                case .registering: LabeledContent("Status", value: "Setting up…")
                case .registered: LabeledContent("Status", value: "On")
                case .failed(let reason):
                    message(reason)
                    Button("Try Again", action: model.update)
                }
            }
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
