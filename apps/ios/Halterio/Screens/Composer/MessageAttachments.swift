import SwiftUI

/// A user message's files, under its bubble: image thumbnails read from the
/// session's computer (`ReadAttachmentChunk`), file chips with names. A tap
/// on an image opens it full screen.
struct MessageAttachments: View {
    var paths: [String]
    var threadID: String

    @State private var opened: OpenedImage?

    var body: some View {
        FlowRow(spacing: 6) {
            ForEach(paths, id: \.self) { path in
                if Attachments.isImagePath(path) {
                    RemoteThumbnail(path: path, threadID: threadID) { data in opened = OpenedImage(path: path, data: data) }
                } else {
                    HStack(spacing: 6) {
                        Image(systemName: "doc").font(.system(size: 12, weight: .medium)).foregroundStyle(Palette.muted)
                        Text(Attachments.fileName(path)).font(.ui(13, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                    }
                    .padding(.horizontal, 10)
                    .frame(height: 34)
                    .background(Palette.selected, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .accessibilityElement(children: .combine)
                }
            }
        }
        .fullScreenCover(item: $opened) { image in
            ImageViewer(image: image)
        }
    }
}

struct OpenedImage: Identifiable {
    var path: String
    var data: Data
    var id: String { path }
}

private struct RemoteThumbnail: View {
    var path: String
    var threadID: String
    var open: (Data) -> Void

    @Environment(Workspace.self) private var workspace
    @State private var image: CGImage?
    @State private var data: Data?
    @State private var failed = false

    var body: some View {
        Button {
            if let data { open(data) }
        } label: {
            ZStack {
                RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Palette.selected)
                if let image {
                    Image(decorative: image, scale: 3).resizable().scaledToFill()
                } else if failed {
                    VStack(spacing: 4) {
                        Image(systemName: "photo").font(.system(size: 15, weight: .medium))
                        Text(Attachments.fileName(path)).font(.ui(10.5)).lineLimit(1).padding(.horizontal, 6)
                    }
                    .foregroundStyle(Palette.faint)
                } else {
                    ProgressView().controlSize(.small)
                }
            }
            .frame(width: 84, height: 84)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.hairline))
        }
        .buttonStyle(.plain)
        .disabled(data == nil)
        .accessibilityLabel(Attachments.fileName(path))
        .task(id: path) {
            do {
                let bytes = try await workspace.attachment(path, threadID: threadID)
                data = bytes
                image = await Task.detached { Attachments.thumbnail(bytes, maxPixels: 252) }.value
                failed = image == nil
            } catch {
                failed = true
            }
        }
    }
}

/// One image, fit to the screen; pinch to zoom, × to close.
private struct ImageViewer: View {
    var image: OpenedImage
    @Environment(\.dismiss) private var dismiss
    @State private var scale: CGFloat = 1
    /// Decoded once, off the main thread, at no more than 2048 px (as on
    /// Android): pinching redraws every frame.
    @State private var picture: CGImage?
    @State private var failed = false

    var body: some View {
        ZStack(alignment: .topTrailing) {
            Color.black.ignoresSafeArea()
            if let picture {
                Image(decorative: picture, scale: 1)
                    .resizable()
                    .scaledToFit()
                    .scaleEffect(scale)
                    .gesture(MagnifyGesture().onChanged { scale = max(1, $0.magnification) }.onEnded { _ in
                        withAnimation(.easeOut(duration: 0.2)) { scale = 1 }
                    })
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .accessibilityElement()
                    .accessibilityLabel(Attachments.fileName(image.path))
                    .accessibilityAddTraits(.isImage)
            } else if failed {
                Text("Couldn’t open this image.")
                    .font(.ui(15))
                    .foregroundStyle(Palette.muted)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ProgressView().tint(.white).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            GlassIconButton(systemImage: "xmark", label: "Close", shortcut: .cancelAction) { dismiss() }
                .padding(12)
        }
        .task(id: image.path) {
            let data = image.data
            picture = await Task.detached { Attachments.thumbnail(data, maxPixels: 2048) }.value
            failed = picture == nil
        }
    }
}
