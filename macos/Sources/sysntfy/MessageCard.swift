import SwiftUI
import SysntfyCore

/// One message in the popover. Clicking it marks it as read.
struct MessageCard: View {
    let session: Session
    let stored: StoredMessage
    @Environment(\.openURL) private var openURL

    private var message: Message { stored.message }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            origin
            HStack(alignment: .top, spacing: 10) {
                if let url = message.iconURL {
                    WebImage(images: session.images, url: url, maxHeight: 32).frame(maxWidth: 32)
                }
                VStack(alignment: .leading, spacing: 3) {
                    if !title.isEmpty {
                        Text(title).font(.headline)
                    }
                    if !message.text.isEmpty {
                        Text(message.text)
                    }
                }
            }
            if let url = message.pictureURL {
                WebImage(images: session.images, url: url, maxHeight: 240)
                    .clipShape(.rect(cornerRadius: 8))
            }
            HStack(alignment: .bottom) {
                buttons
                Spacer()
                Button("Delete", systemImage: "trash") { session.delete(message.id) }
                    .labelStyle(.iconOnly)
                    .buttonStyle(.borderless)
                    .help("Delete")
            }
            if let failure {
                Text(failure).foregroundStyle(.red)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color(nsColor: .controlBackgroundColor), in: .rect(cornerRadius: 12))
        .contentShape(.rect)
        .onTapGesture(perform: markRead)
        .accessibilityElement(children: .contain)
        .accessibilityAction(named: "Mark as Read", markRead)
    }

    /// Unread dot, topic, and labels on the left, and the age on the right.
    private var origin: some View {
        HStack(spacing: 6) {
            if !stored.isRead {
                Circle()
                    .fill(message.isUrgent ? AnyShapeStyle(.red) : AnyShapeStyle(.tint))
                    .frame(width: 8, height: 8)
                    .accessibilityLabel(message.isUrgent ? "Urgent, unread" : "Unread")
            }
            Text(message.topic).fontWeight(.semibold)
            Text(message.labels.joined(separator: ", ")).truncationMode(.tail)
            Spacer()
            TimelineView(.everyMinute) { _ in Text(message.age(at: .now)) }
        }
        .lineLimit(1)
        .font(.subheadline)
        .foregroundStyle(.secondary)
    }

    private var title: String {
        [message.emoji, message.title ?? ""].filter { !$0.isEmpty }.joined(separator: " ")
    }

    @ViewBuilder private var buttons: some View {
        let buttons = Array(message.buttons.enumerated())
        // The first answer stands out, like the default button of a dialog.
        let main = message.buttons.firstIndex {
            if case .send = $0 { true } else { false }
        }
        let row = ForEach(buttons, id: \.offset) { position, button in
            if position == main {
                view(of: button).buttonStyle(.borderedProminent)
            } else {
                view(of: button).buttonStyle(.bordered)
            }
        }
        // Side by side if there is room, otherwise below each other.
        ViewThatFits(in: .horizontal) {
            HStack { row }
            VStack(alignment: .leading) { row }
        }
    }

    @ViewBuilder private func view(of button: MessageButton) -> some View {
        switch button {
        case .open(let label, let url):
            Button(label) {
                openURL(url)
                markRead()
            }
            .help(url.absoluteString)
        case .copy(let label, let text):
            Button(label) {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(text, forType: .string)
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

/// An image from the web, which takes no room until it is there. It is never enlarged.
private struct WebImage: View {
    let images: ImageLoader
    let url: URL
    let maxHeight: CGFloat
    @State private var image: CGImage?

    var body: some View {
        ZStack {
            if let image {
                Image(decorative: image, scale: 1)
                    .resizable()
                    .scaledToFit()
                    .frame(
                        maxWidth: CGFloat(image.width),
                        maxHeight: min(maxHeight, CGFloat(image.height)))
            }
        }
        .task(id: url) { image = await images.image(at: url) }
    }
}
