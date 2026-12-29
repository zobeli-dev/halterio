import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

/// The composer's "+": Photos, Camera, Files, and Slash command. Picked files
/// go to the composer's attachments (`Workspace.draftAttachments[key]`).
/// While dictating, `cancel` makes it the × that drops the recording.
struct AddMenu: View {
    var key: String
    @Binding var problem: String?
    var cancel: (() -> Void)?
    var startSlash: () -> Void

    @Environment(Workspace.self) private var workspace
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var showPhotos = false
    @State private var showFiles = false
    @State private var showCamera = false
    @State private var photoItems: [PhotosPickerItem] = []

    private var count: Int { workspace.draftAttachments[key]?.count ?? 0 }

    var body: some View {
        Menu {
            Button { showPhotos = true } label: { Label("Photos", systemImage: "photo.on.rectangle") }
            if UIImagePickerController.isSourceTypeAvailable(.camera) {
                Button { showCamera = true } label: { Label("Camera", systemImage: "camera") }
            }
            Button { showFiles = true } label: { Label("Files", systemImage: "folder") }
            Divider()
            Button(action: startSlash) { Label("Slash command", systemImage: "slash.circle") }
        } label: {
            Image(systemName: "plus")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(Palette.text)
                .frame(width: 32, height: 32)
                .background(Color.white.opacity(0.06), in: Circle())
                .frame(width: 38, height: Metrics.minTarget)
                .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .accessibilityLabel("Add")
        .rotationEffect(.degrees(cancel == nil ? 0 : 45))
        .animation(DictationMotion.micro(arriving: cancel != nil, reduced: reduceMotion), value: cancel != nil)
        .allowsHitTesting(cancel == nil)
        .accessibilityHidden(cancel != nil)
        .overlay {
            if let cancel {
                Button(action: cancel) { Color.clear.contentShape(Rectangle()) }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Cancel dictation")
            }
        }
        .photosPicker(
            isPresented: $showPhotos, selection: $photoItems,
            maxSelectionCount: max(1, Attachments.maxCount - count), matching: .images
        )
        .onChange(of: photoItems) { _, items in
            guard !items.isEmpty else { return }
            photoItems = []
            Task { await addPhotos(items) }
        }
        .fileImporter(isPresented: $showFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            switch result {
            case let .success(urls): Task { await addFiles(urls) }
            case let .failure(error): problem = "Couldn’t open that file. \(error.localizedDescription)"
            }
        }
        .fullScreenCover(isPresented: $showCamera) {
            CameraPicker { data in
                if let data { add([(nil, data, true)]) }
            }
            .ignoresSafeArea()
        }
    }

    private func addPhotos(_ items: [PhotosPickerItem]) async {
        var picked: [(name: String?, data: Data, isImage: Bool)] = []
        for item in items {
            guard let data = try? await item.loadTransferable(type: Data.self) else {
                problem = "Couldn’t load one of the photos."
                continue
            }
            picked.append((nil, data, true))
        }
        add(picked)
    }

    private func addFiles(_ urls: [URL]) async {
        var picked: [(name: String?, data: Data, isImage: Bool)] = []
        for url in urls {
            switch await AttachmentLoader.read(url) {
            case let .success(file): picked.append(file)
            case let .failure(error): problem = error.message
            }
        }
        add(picked)
    }

    /// Converted, named and size-checked, then added (12 at most).
    private func add(_ picked: [(name: String?, data: Data, isImage: Bool)]) {
        var list = workspace.draftAttachments[key] ?? []
        for file in picked {
            guard list.count < Attachments.maxCount else {
                problem = "A message can carry \(Attachments.maxCount) files at most."
                break
            }
            var data = file.data
            var ext = file.name.map { ($0 as NSString).pathExtension.lowercased() }.flatMap { $0.isEmpty ? nil : $0 }
            var isImage = file.isImage
            if isImage {
                if let photo = Attachments.preparePhoto(data) {
                    data = photo.data
                    ext = photo.fileExtension
                } else {
                    isImage = false
                }
            }
            let name = Attachments.name(original: file.name, fileExtension: ext, isImage: isImage, index: list.count)
            if let reason = Attachments.problem(name: name, size: data.count) {
                problem = reason
                continue
            }
            list.append(ComposerAttachment(name: name, data: data, isImage: isImage))
        }
        workspace.draftAttachments[key] = list
    }
}

/// Reading a file picked in Files, off the main thread.
enum AttachmentLoader {
    struct Failure: Error { var message: String }

    static func read(_ url: URL) async -> Result<(name: String?, data: Data, isImage: Bool), Failure> {
        await Task.detached {
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            let name = url.lastPathComponent
            // Too big is refused before it is read into memory.
            if let size = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize, !Attachments.fits(size: size) {
                return .failure(Failure(message: Attachments.problem(name: name, size: size) ?? ""))
            }
            guard let data = try? Data(contentsOf: url) else {
                return .failure(Failure(message: "Couldn’t read \(name)."))
            }
            let isImage = UTType(filenameExtension: url.pathExtension)?.conforms(to: .image) ?? false
            return .success((name, data, isImage))
        }.value
    }
}

/// The files picked for the next message, above the text: image thumbnails
/// and file chips, each with a remove ×; a bar while they upload.
struct AttachmentStrip: View {
    var key: String
    @Binding var problem: String?

    @Environment(Workspace.self) private var workspace

    var body: some View {
        let items = workspace.draftAttachments[key] ?? []
        let progress = workspace.uploads[key]
        if !items.isEmpty || problem != nil {
            VStack(alignment: .leading, spacing: 8) {
                if !items.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(items) { item in
                                AttachmentTile(item: item, removable: progress == nil) {
                                    workspace.draftAttachments[key]?.removeAll { $0.id == item.id }
                                }
                            }
                        }
                        .padding(.top, 6)
                        .padding(.trailing, 6)
                    }
                }
                if let progress {
                    ProgressView(value: progress)
                        .tint(Palette.accent)
                        .accessibilityLabel("Uploading files")
                }
                if let problem {
                    HStack(alignment: .top, spacing: 6) {
                        Text(problem).font(.ui(12.5)).foregroundStyle(Palette.danger).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                        Button { self.problem = nil } label: {
                            Image(systemName: "xmark").font(.system(size: 9, weight: .bold)).foregroundStyle(Palette.faint)
                                .frame(width: 24, height: 24)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Dismiss")
                    }
                }
            }
        }
    }
}

private struct AttachmentTile: View {
    var item: ComposerAttachment
    var removable: Bool
    var remove: () -> Void

    var body: some View {
        Group {
            if item.isImage, let image = Attachments.thumbnail(item.data, maxPixels: 168) {
                Image(decorative: image, scale: 3)
                    .resizable()
                    .scaledToFill()
                    .frame(width: 56, height: 56)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            } else {
                HStack(spacing: 8) {
                    Image(systemName: "doc").font(.system(size: 15, weight: .medium)).foregroundStyle(Palette.muted)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(item.name).font(.ui(13, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                        Text(Attachments.sizeLabel(item.size)).font(.ui(11.5)).foregroundStyle(Palette.faint)
                    }
                    .frame(maxWidth: 140, alignment: .leading)
                }
                .padding(.horizontal, 10)
                .frame(height: 56)
                .background(Color.white.opacity(0.06), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            }
        }
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.hairline))
        .overlay(alignment: .topTrailing) {
            if removable {
                Button(action: remove) {
                    Image(systemName: "xmark")
                        .font(.system(size: 8.5, weight: .bold))
                        .foregroundStyle(Palette.text)
                        .frame(width: 20, height: 20)
                        .background(Palette.selected, in: Circle())
                        .overlay(Circle().strokeBorder(Palette.edge))
                        // Drawn at 20 pt, tapped within 44 pt.
                        .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .offset(x: 16, y: -16)
                .accessibilityLabel("Remove \(item.name)")
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(item.name)
    }
}

/// The camera, for one photo (JPEG).
struct CameraPicker: UIViewControllerRepresentable {
    var done: (Data?) -> Void

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ controller: UIImagePickerController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(done: done) }

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let done: (Data?) -> Void
        init(done: @escaping (Data?) -> Void) { self.done = done }

        func imagePickerController(_ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            let image = info[.originalImage] as? UIImage
            picker.dismiss(animated: true)
            done(image?.jpegData(compressionQuality: 0.9))
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) {
            picker.dismiss(animated: true)
            done(nil)
        }
    }
}
