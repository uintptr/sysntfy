import Foundation

/// One line of the JSON stream that an ntfy server sends.
enum StreamLine: Equatable {
    /// The subscription is established. The messages that were missed come next.
    case open
    /// A sign of life from the server. Everything that was missed is here by then.
    case keepalive
    case message(Message)
    /// A message was deleted on another device, or on this one. This has an identifier and a time
    /// of its own, but the topic and the sequence of that message.
    case deletion(Message)
    /// A message was marked as read on another device, or its question was answered. This has the
    /// same fields as a deletion, and ``Message/answer``.
    case reading(Message)
    /// An event that this app does not know about.
    case other
}

extension StreamLine: Decodable {
    private enum CodingKeys: CodingKey {
        case event
    }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(String.self, forKey: .event) {
        case "open": self = .open
        case "keepalive": self = .keepalive
        case "message": self = .message(try Message(from: decoder))
        case "message_delete": self = .deletion(try Message(from: decoder))
        case "message_clear": self = .reading(try Message(from: decoder))
        default: self = .other
        }
    }
}

/// A published ntfy message.
public struct Message: Equatable, Sendable, Identifiable {
    /// Identifier assigned by the server.
    public var id: String
    /// Identifier shared by all updates of a notification, if the publisher chose one.
    public var sequenceID: String?
    /// Publication time, in seconds since 1970.
    public var time: Int
    /// Topic the message was published to.
    public var topic: String
    /// Optional title.
    public var title: String?
    /// Message text.
    public var text = ""
    /// Priority from 1 (min) to 5 (max).
    public var priority = 3
    /// Tags, some of which are emoji shortcodes.
    public var tags: [String] = []
    /// Address to open, attached to the message.
    public var click: String?
    /// Address of the icon to show next to the message.
    public var icon: String?
    /// Buttons sent with the message, including ones that this app does not support.
    public var actions: [Action] = []
    /// Attached file.
    public var attachment: Attachment?
}

/// A button sent with a message.
public enum Action: Equatable, Sendable {
    case view(label: String, url: String)
    case http(HTTPAction)
    case copy(label: String, value: String)
    case question(Question)
    /// Not a button, but the answer to the question.
    case answer(Answer)
    /// An action that has no meaning on a computer, such as an Android broadcast.
    case unsupported
}

/// The request behind an answer button.
public struct HTTPAction: Equatable, Sendable {
    var label: String
    var url: String
    var method = "POST"
    var headers: [String: String] = [:]
    var body = ""
}

/// A file attached to a message.
public struct Attachment: Equatable, Sendable, Codable {
    /// File name.
    public var name: String
    /// Address to download it from.
    public var url: String
    /// Kind of file, such as `image/png`, when the server knows it.
    public var type: String?
}

/// A button to show under a message.
public enum MessageButton: Equatable, Sendable {
    /// Opens a web page.
    case open(label: String, url: URL)
    /// Copies text to the clipboard.
    case copy(label: String, text: String)
    /// Sends the request of the action at a position in ``Message/actions``.
    case send(label: String, index: Int)
}

/// Turn text from a message into an address, if it is a web page.
///
/// Messages can come from anyone who knows the topic, so `file:` and custom schemes that could
/// start local programs are refused.
func webURL(_ text: String) -> URL? {
    guard let url = URL(string: text),
        let scheme = url.scheme?.lowercased(), ["https", "http"].contains(scheme),
        url.host()?.isEmpty == false
    else { return nil }
    return url
}

/// Turn the link of a message into an address, if it is a web page or opens an email.
///
/// The addresses of emails are only for the iPhone: a notification about an email can open it in
/// Apple's or Google's mail app there.
func linkURL(_ text: String, mailSchemes: Set<String> = mailSchemes) -> URL? {
    if let url = URL(string: text), let scheme = url.scheme?.lowercased(),
        mailSchemes.contains(scheme)
    {
        return url
    }
    return webURL(text)
}

#if os(iOS)
    private let mailSchemes: Set = ["message", "googlegmail"]
#else
    private let mailSchemes: Set<String> = []
#endif

extension Message {
    /// Lowest priority that is highlighted as urgent.
    static let urgentPriority = 4

    /// Whether the message should stand out from ordinary ones.
    public var isUrgent: Bool {
        priority >= Self.urgentPriority
    }

    /// Identifier that the server uses to update or delete the notification.
    public var sequence: String {
        sequenceID ?? id
    }

    /// The tags that are emoji shortcodes, as one string of emoji.
    public var emoji: String {
        tags.compactMap(Emoji.named).joined()
    }

    /// The emoji to show as a picture, and the title without it.
    ///
    /// The emoji is the first one of the tags, or one at the start of the title. Any others stay
    /// in the title, and so does the first one if the message has an icon, which is the picture. If
    /// nothing is left of the title, it is the name of the topic.
    public var heading: (emoji: String?, title: String) {
        var text = [emoji, title ?? ""].filter { !$0.isEmpty }.joined(separator: " ")
        var picture: String?
        if iconURL == nil, let first = text.first, first.isEmoji {
            picture = String(text.removeFirst())
        }
        text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return (picture, text.isEmpty ? topic : text)
    }

    /// The tags that are not emoji shortcodes.
    public var labels: [String] {
        tags.filter { Emoji.named($0) == nil }
    }

    /// When the message was published.
    public var date: Date {
        Date(timeIntervalSince1970: TimeInterval(time))
    }

    /// How long ago the message was published, such as "5m" or "3h".
    public func age(at now: Date) -> String {
        formatAge(seconds: Int(now.timeIntervalSince1970) - time)
    }

    /// Address of the icon to show next to the message.
    public var iconURL: URL? {
        icon.flatMap(webURL)
    }

    /// Address of the attachment, if it is a picture to show in the message.
    public var pictureURL: URL? {
        guard let attachment, attachment.type?.hasPrefix("image/") == true else { return nil }
        return webURL(attachment.url)
    }

    /// The request to send for the action at a position, if it has a usable one.
    func request(at index: Int) -> HTTPAction? {
        guard actions.indices.contains(index), case .http(let action) = actions[index],
            webURL(action.url) != nil
        else { return nil }
        return action
    }

    /// What a tap on the notification opens, if the message has a link.
    public var link: URL? {
        click.flatMap { linkURL($0) }
    }

    /// The buttons to show, without unsafe links and actions that only work on a phone.
    public var buttons: [MessageButton] {
        func open(_ label: String, _ url: String) -> MessageButton? {
            webURL(url).map { .open(label: label, url: $0) }
        }
        let links = [
            link.map { .open(label: "Open Link", url: $0) },
            attachment.flatMap { open($0.name, $0.url) },
        ]
        let answers = actions.enumerated().map { index, action -> MessageButton? in
            switch action {
            case .view(let label, let url): open(label, url)
            case .copy(let label, let value): .copy(label: label, text: value)
            case .http(let action):
                request(at: index) == nil ? nil : .send(label: action.label, index: index)
            case .question, .answer, .unsupported: nil
            }
        }
        return (links + answers).compactMap(\.self)
    }
}

/// Describe an age briefly, such as "5m" or "3h". Negative ages count as just now.
func formatAge(seconds: Int) -> String {
    let (minute, hour, day) = (60, 3600, 86_400)
    return switch seconds {
    case ..<minute: "now"
    case ..<hour: "\(seconds / minute)m"
    case ..<day: "\(seconds / hour)h"
    default: "\(seconds / day)d"
    }
}

// The JSON format. Swift can write this code by itself, but only for types whose fields are all
// present, and most fields of a message are optional.

extension Message: Codable {
    private enum CodingKeys: String, CodingKey {
        case id, time, topic, title, priority, tags, click, icon, actions, attachment
        case sequenceID = "sequence_id"
        case text = "message"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        sequenceID = try fields.decodeIfPresent(String.self, forKey: .sequenceID)
        time = try fields.decode(Int.self, forKey: .time)
        topic = try fields.decode(String.self, forKey: .topic)
        title = try fields.decodeIfPresent(String.self, forKey: .title)
        text = try fields.decodeIfPresent(String.self, forKey: .text) ?? text
        priority = try fields.decodeIfPresent(Int.self, forKey: .priority) ?? priority
        tags = try fields.decodeIfPresent([String].self, forKey: .tags) ?? tags
        click = try fields.decodeIfPresent(String.self, forKey: .click)
        icon = try fields.decodeIfPresent(String.self, forKey: .icon)
        actions = try fields.decodeIfPresent([Action].self, forKey: .actions) ?? actions
        attachment = try fields.decodeIfPresent(Attachment.self, forKey: .attachment)
    }
}

extension Action: Codable {
    private enum CodingKeys: CodingKey {
        case action, label, url, value
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        func text(_ key: CodingKeys) throws -> String {
            try fields.decode(String.self, forKey: key)
        }
        switch try text(.action) {
        case "view": self = .view(label: try text(.label), url: try text(.url))
        case "http": self = .http(try HTTPAction(from: decoder))
        case "copy": self = .copy(label: try text(.label), value: try text(.value))
        case "question": self = .question(try Question(from: decoder))
        case "answer": self = .answer(try Answer(from: decoder))
        default: self = .unsupported
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .view(let label, let url):
            try fields.encode("view", forKey: .action)
            try fields.encode(label, forKey: .label)
            try fields.encode(url, forKey: .url)
        case .http(let action):
            try fields.encode("http", forKey: .action)
            try action.encode(to: encoder)
        case .copy(let label, let value):
            try fields.encode("copy", forKey: .action)
            try fields.encode(label, forKey: .label)
            try fields.encode(value, forKey: .value)
        case .question(let question):
            try fields.encode("question", forKey: .action)
            try question.encode(to: encoder)
        case .answer(let answer):
            try fields.encode("answer", forKey: .action)
            try answer.encode(to: encoder)
        case .unsupported:
            try fields.encode("unsupported", forKey: .action)
        }
    }
}

extension HTTPAction: Codable {
    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        label = try fields.decode(String.self, forKey: .label)
        url = try fields.decode(String.self, forKey: .url)
        method = try fields.decodeIfPresent(String.self, forKey: .method) ?? method
        headers = try fields.decodeIfPresent([String: String].self, forKey: .headers) ?? headers
        body = try fields.decodeIfPresent(String.self, forKey: .body) ?? body
    }
}
