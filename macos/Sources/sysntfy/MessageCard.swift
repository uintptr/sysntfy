import SwiftUI
import SysntfyCore

/// One message in the popover. Clicking it marks it as read.
struct MessageCard: View {
    let session: Session
    let stored: StoredMessage
    @Environment(\.openURL) private var openURL
    @Environment(\.colorScheme) private var colorScheme
    @State private var isHovered = false

    private var message: Message { stored.message }

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            picture
            VStack(alignment: .leading, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    heading
                    if !message.text.isEmpty {
                        Text(message.text)
                    }
                    if !details.isEmpty {
                        Text(details).font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
                if let url = message.pictureURL {
                    WebImage(images: session.images, url: url, maxHeight: 240) {}
                        .clipShape(.rect(cornerRadius: 8))
                }
                if !message.buttons.isEmpty {
                    buttons
                }
                if let failure {
                    Text(failure).foregroundStyle(.red)
                }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(background, in: .rect(cornerRadius: 14, style: .continuous))
        .contentShape(.rect)
        .onTapGesture(perform: markRead)
        .onHover { isHovered = $0 }
        .accessibilityElement(children: .contain)
        .accessibilityAction(named: "Mark as Read", markRead)
    }

    /// Lighter than the popover, in light and in dark mode.
    private var background: AnyShapeStyle {
        colorScheme == .dark ? AnyShapeStyle(.fill.quaternary) : AnyShapeStyle(.background)
    }

    /// The icon of the message or of its topic, with a badge while it is unread.
    private var picture: some View {
        Group {
            let tile = TopicTile(topic: message.topic, emoji: message.heading.emoji)
            if let url = message.iconURL {
                WebImage(images: session.images, url: url, maxHeight: 32) { tile }
                    .frame(width: 32, height: 32)
                    .clipShape(.rect(cornerRadius: 8, style: .continuous))
            } else {
                tile
            }
        }
        .overlay(alignment: .topTrailing) {
            if !stored.isRead {
                badge.offset(x: 4, y: -4)
            }
        }
    }

    @ViewBuilder private var badge: some View {
        if message.isUrgent {
            Image(systemName: "exclamationmark.circle.fill")
                .foregroundStyle(.white, .red)
                .accessibilityLabel("Urgent, unread")
        } else {
            Circle().fill(.tint).frame(width: 10, height: 10).accessibilityLabel("Unread")
        }
    }

    /// The title on the left, and the age and "Delete" on the right.
    ///
    /// "Delete" is at the same place in every card, whatever its height. After a deletion, the next
    /// card moves up, so its button is already under the mouse.
    private var heading: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(message.heading.title).font(.headline)
            Spacer(minLength: 0)
            TimelineView(.everyMinute) { _ in Text(message.age(at: .now)) }
                .font(.subheadline)
                .monospacedDigit()
                .foregroundStyle(.secondary)
                .help(message.date.formatted(date: .complete, time: .shortened))
            Button {
                session.delete(message.id)
            } label: {
                // The padding makes it easier to hit. The one below takes the room back.
                Label("Delete", systemImage: "trash")
                    // Quiet until the mouse is on the card, because every card has one.
                    .foregroundStyle(isHovered ? .primary : .secondary)
                    .padding(8)
                    .contentShape(.rect)
            }
            .labelStyle(.iconOnly)
            .buttonStyle(.plain)
            .padding(-8)
            .help("Delete")
        }
    }

    /// The topic, unless it is already the title, and the labels.
    private var details: String {
        let topic = message.heading.title == message.topic ? [] : [message.topic]
        return (topic + message.labels).joined(separator: " · ")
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

/// An image from the web, or a placeholder until it is there. It is never enlarged.
private struct WebImage<Placeholder: View>: View {
    let images: ImageLoader
    let url: URL
    let maxHeight: CGFloat
    @ViewBuilder let placeholder: Placeholder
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
            } else {
                placeholder
            }
        }
        .task(id: url) { image = await images.image(at: url) }
    }
}
