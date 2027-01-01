import SwiftUI
import SysntfyCore
import SysntfyViews

/// The settings window. Every change is saved and used right away.
struct SettingsView: View {
    private enum Field {
        case server
        case token
    }

    // `@Bindable` lets text fields and switches change the form.
    @Bindable var form: SettingsForm
    @State private var login = LoginItem()
    @FocusState private var focus: Field?

    var body: some View {
        // Leave room for the title bar.
        FittingHeight(max: (NSScreen.main?.visibleFrame.height ?? 800) - 40) { sections }
            .frame(width: 580)
            // Leaving both fields is enough to save them, as in the settings of macOS. Only
            // together, because a new token may be for the address that is typed next, and must not
            // be sent to the old one.
            .onChange(of: focus) {
                if focus == nil { form.saveServer() }
            }
    }

    private var sections: some View {
        Form {
            Section("Server") {
                TextField("Address", text: $form.server, prompt: Text(verbatim: "https://ntfy.sh"))
                    .focused($focus, equals: .server)
                    .onSubmit(form.saveServer)
                SecureField("Access token", text: $form.token, prompt: Text("Optional"))
                    .focused($focus, equals: .token)
                    // Not saved yet, because the address may have to change first.
                    .onSubmit { focus = .server }
                message(form.serverError)
            }
            Section {
                ForEach(form.topics) { topic in
                    TopicRow(topic: Binding(get: { topic }, set: form.update)) {
                        form.remove(topic)
                    }
                }
                HStack {
                    TextField("New topic", text: $form.newTopic, prompt: Text("Add a topic"))
                        .labelsHidden()
                        .onSubmit(form.addTopic)
                    Button("Add", action: form.addTopic).disabled(form.newTopic.isEmpty)
                }
                message(form.topicError)
            } header: {
                Text("Topics")
            } footer: {
                Text(
                    """
                    Turn a topic off to ignore its new messages for now. The moon sets quiet hours: \
                    new messages stay hidden until they end, except for high-priority ones.
                    """
                )
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            Section("General") {
                Toggle("Open at login", isOn: $login.isEnabled)
                message(login.error)
                LabeledContent("Version", value: version)
            }
        }
        .formStyle(.grouped)
    }

    private var version: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
    }

    @ViewBuilder private func message(_ error: String?) -> some View {
        if let error {
            Text(error).foregroundStyle(.red)
        }
    }
}
