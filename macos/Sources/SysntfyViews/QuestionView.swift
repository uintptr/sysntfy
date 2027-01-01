import SwiftUI
import SysntfyCore

#if os(iOS)
    /// The switches are higher than their text.
    private let togglePadding: CGFloat = 4
#else
    private let togglePadding: CGFloat = 0
#endif

/// The question of a message, with what is needed to answer it, or with its answer.
public struct QuestionView: View {
    private let session: Session
    private let message: Message
    @State private var picked: Set<String> = []
    @State private var text = ""
    /// Only changes when the time is over.
    @State private var now = Date.now

    public init(session: Session, message: Message) {
        self.session = session
        self.message = message
    }

    public var body: some View {
        if let answer = message.answer {
            // Not a `Label`, which has wide margins in a list on the iPhone.
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(.tint)
                Text(answer.summary)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Answer: \(answer.summary)")
        } else if let question = message.question {
            Group {
                if question.isOpen(at: now) {
                    form(question, session.answerStatus(message.id))
                } else {
                    Text("Not answered in time").foregroundStyle(.secondary)
                }
            }
            .task(id: question.end) {
                guard let end = question.end else { return }
                try? await Task.sleep(for: .seconds(end.timeIntervalSinceNow))
                now = .now
            }
        }
    }

    private func form(_ question: Question, _ status: AnswerStatus?) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Group {
                if question.allowsSeveral {
                    ForEach(question.choices, id: \.self) { choice in
                        Toggle(choice, isOn: isPicked(choice)).padding(.vertical, togglePadding)
                    }
                } else if !question.choices.isEmpty {
                    let buttons = ForEach(question.choices, id: \.self) { choice in
                        Button {
                            send(Answer(choices: [choice]))
                        } label: {
                            // Otherwise, macOS cuts off a long one.
                            Text(choice).lineLimit(nil).multilineTextAlignment(.leading)
                        }
                    }
                    // Side by side if there is room, otherwise below each other.
                    ViewThatFits(in: .horizontal) {
                        HStack { buttons }
                        VStack(alignment: .leading) { buttons }
                    }
                }
                if question.allowsText || question.allowsSeveral {
                    draft(question)
                }
            }
            .disabled(status == .sending || status == .sent)
            if case .failed(let reason) = status {
                Text(reason).foregroundStyle(.red)
            }
        }
        .buttonStyle(.bordered)
    }

    /// The text field, and the button for everything that one click cannot answer.
    private func draft(_ question: Question) -> some View {
        let answer = Answer(
            choices: question.choices.filter(picked.contains),
            text: text.trimmingCharacters(in: .whitespacesAndNewlines))
        let isEmpty = answer == Answer()
        return HStack {
            if question.allowsText {
                TextField(question.choices.isEmpty ? "Answer" : "Other answer", text: $text)
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { if !isEmpty { send(answer) } }
            }
            Button("Send") { send(answer) }.disabled(isEmpty)
        }
    }

    private func isPicked(_ choice: String) -> Binding<Bool> {
        Binding {
            picked.contains(choice)
        } set: {
            if $0 { picked.insert(choice) } else { picked.remove(choice) }
        }
    }

    private func send(_ answer: Answer) {
        session.answer(message.id, with: answer)
    }
}
