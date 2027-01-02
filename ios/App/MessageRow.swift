import SwiftUI
import SysntfyCore
import SysntfyViews

/// One message in the list. Tapping it marks it as read.
struct MessageRow: View {
    let session: Session
    let stored: StoredMessage
    @Environment(\.openURL) private var openURL

    private var message: Message { stored.message }

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            picture
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline) {
                    Text(message.heading.title).font(.headline)
                    Spacer()
                    if !stored.isRead {
                        Circle()
                            .fill(message.isUrgent ? AnyShapeStyle(.red) : AnyShapeStyle(.tint))
                            .frame(width: 9, height: 9)
                            .accessibilityLabel(message.isUrgent ? "Urgent, unread" : "Unread")
                    }
                    TimelineView(.everyMinute) { _ in Text(message.age(at: .now)) }
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                if !message.text.isEmpty {
                    Text(message.text)
                }
                if !details.isEmpty {
                    Text(details).font(.subheadline).foregroundStyle(.secondary)
                }
                if let url = message.pictureURL {
                    WebImage(images: session.images, url: url, maxHeight: 240) {}
                        .clipShape(.rect(cornerRadius: 8))
                }
                QuestionView(session: session, message: message)
                ForEach(Array(message.buttons.enumerated()), id: \.offset) { _, button in
                    view(of: button)
                }
                .buttonStyle(.bordered)
                if let failure {
                    Text(failure).foregroundStyle(.red)
                }
            }
        }
        .contentShape(.rect)
        .onTapGesture(perform: markRead)
    }

    @ViewBuilder private var picture: some View {
        let tile = TopicTile(topic: message.topic, emoji: message.heading.emoji, size: 36)
        if let url = message.iconURL {
            WebImage(images: session.images, url: url, maxHeight: 36) { tile }
                .frame(width: 36, height: 36)
                .clipShape(.rect(cornerRadius: 9, style: .continuous))
        } else {
            tile
        }
    }

    /// The topic, unless the title already says it, and the labels.
    private var details: String {
        let label = session.configuration.label(of: stored.topic)
        let topic = message.heading.title == label ? [] : [label]
        return (topic + message.labels).joined(separator: " · ")
    }

    @ViewBuilder private func view(of button: MessageButton) -> some View {
        switch button {
        case .open(let label, let url):
            Button(label) {
                openURL(url)
                markRead()
            }
        case .copy(let label, let text):
            Button(label) {
                UIPasteboard.general.string = text
                markRead()
            }
        case .send(let label, let index):
            let status = session.answerStatus(message.id, index: index)
            Button {
                session.answer(message.id, index: index)
            } label: {
                switch status {
                case .sending: Text("\(label)…")
                case .sent: Label(label, systemImage: "checkmark")
                case .failed, nil: Text(label)
                }
            }
            .disabled(status == .sending || status == .sent)
        }
    }

    /// Why an answer to this message was not sent.
    private var failure: String? {
        for case .send(let label, let index) in message.buttons {
            if case .failed(let reason) = session.answerStatus(message.id, index: index) {
                return "“\(label)” was not sent. \(reason)"
            }
        }
        return nil
    }

    private func markRead() {
        if !stored.isRead {
            session.markRead(message.id)
        }
    }
}
