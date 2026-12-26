import SwiftUI
import SysntfyCore

/// The settings window. Every change is saved and used right away.
struct SettingsView: View {
    private enum Field {
        case server
        case token
    }

    // `@Bindable` lets text fields and switches change the form.
    @Bindable var form: SettingsForm
    @FocusState private var focus: Field?

    var body: some View {
        Form {
            Section("Server") {
                TextField("Address", text: $form.server, prompt: Text(verbatim: "https://ntfy.sh"))
                    .focused($focus, equals: .server)
                    .onSubmit(form.saveServer)
                SecureField("Access token", text: $form.token, prompt: Text("Optional"))
                    .focused($focus, equals: .token)
                    .onSubmit(form.saveServer)
                message(form.serverError)
            }
            Section {
                ForEach(form.topics) { topicRow($0) }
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
                Text("Turn a topic off to ignore its new messages for now.")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            Section("General") {
                Toggle("Open at login", isOn: $form.opensAtLogin)
                message(form.loginError)
                LabeledContent("Version", value: version)
            }
        }
        .formStyle(.grouped)
        .frame(width: 480)
        .frame(minHeight: 460)
        .fixedSize(horizontal: false, vertical: true)
        // Leaving a field is enough to save it, as in the settings of macOS.
        .onChange(of: focus, form.saveServer)
    }

    private var version: String {
        Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
    }

    @ViewBuilder private func message(_ error: String?) -> some View {
        if let error {
            Text(error).foregroundStyle(.red)
        }
    }

    private func topicRow(_ topic: Topic) -> some View {
        HStack {
            TopicTile(topic: topic.name, size: 20).opacity(topic.isEnabled ? 1 : 0.4)
            Text(topic.name).foregroundStyle(topic.isEnabled ? .primary : .secondary)
            Spacer()
            Button("Remove", systemImage: "minus.circle") { form.remove(topic) }
                .labelStyle(.iconOnly)
                .buttonStyle(.borderless)
                .help("Remove")
            Toggle(
                "Show messages from \(topic.name)",
                isOn: Binding(get: { topic.isEnabled }, set: { form.enable(topic, $0) })
            )
            .labelsHidden()
            .toggleStyle(.switch)
        }
    }
}
