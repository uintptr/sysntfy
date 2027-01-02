import PhotosUI
import SwiftUI
import SysntfyCore

/// The picture and the name of a topic in the settings. Its context menu changes the picture, if the
/// server has pictures of topics.
struct TopicHeading: View {
    let server: ServerForm
    let row: ServerForm.Row
    let pictureSize: CGFloat
    @State private var isChoosingFile = false
    @State private var isChoosingPhoto = false
    @State private var photo: PhotosPickerItem?
    @State private var isSending = false

    var body: some View {
        HStack {
            TopicPicture(
                images: server.images, url: row.icon, topic: row.topic.name, size: pictureSize
            )
            .opacity(row.topic.isEnabled && !isSending ? 1 : 0.4)
            .overlay {
                if isSending {
                    ProgressView().controlSize(.small)
                }
            }
            Text(row.topic.name).foregroundStyle(row.topic.isEnabled ? .primary : .secondary)
        }
        // Otherwise, the gap between the two is not part of it.
        .contentShape(.rect)
        // There is no menu if this is empty.
        .contextMenu {
            if server.hasTopicIcons {
                menu.disabled(isSending)
            }
        }
        .fileImporter(isPresented: $isChoosingFile, allowedContentTypes: [.image]) { result in
            send { try await Self.read(result.get()) }
        }
        .photosPicker(isPresented: $isChoosingPhoto, selection: $photo, matching: .images)
        .onChange(of: photo) {
            guard let photo else { return }
            // So that the same one can be chosen again.
            self.photo = nil
            send { try await photo.loadTransferable(type: Data.self) ?? Data() }
        }
    }

    @ViewBuilder private var menu: some View {
        #if os(macOS)
            Button("Choose Picture…", systemImage: "photo") { isChoosingFile = true }
        #else
            Button("Choose Photo…", systemImage: "photo") { isChoosingPhoto = true }
            Button("Choose File…", systemImage: "folder") { isChoosingFile = true }
        #endif
        if row.icon != nil {
            Button("Remove Picture", systemImage: "trash", role: .destructive) { send(nil) }
        }
    }

    /// Set the picture, or remove it if there is no new one.
    private func send(_ picture: (() async throws -> Data)?) {
        isSending = true
        Task {
            await server.changeIcon(of: row.id, to: picture)
            isSending = false
        }
    }

    /// Read a file away from the main thread, because it may have to come from iCloud first.
    nonisolated private static func read(_ file: URL) async throws -> Data {
        // iOS only allows it in between these two calls.
        let isProtected = file.startAccessingSecurityScopedResource()
        defer {
            if isProtected { file.stopAccessingSecurityScopedResource() }
        }
        return try Data(contentsOf: file)
    }
}
