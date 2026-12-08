import DuoloKit
import PhotosUI
import SwiftUI
import UIKit

/// Images going with a message (docs/design/attachments.md): picked from the library or taken, shown above the input,
/// sent with the message. Android's Images.kt is the same.
struct ImageButton: View {
    @Environment(AppModel.self) private var model
    @Binding var images: [MessageImage]
    @State private var picking = false
    @State private var shooting = false
    @State private var picked: [PhotosPickerItem] = []

    private var room: Int { MessageImage.max - images.count }

    var body: some View {
        let t = model.t
        Menu {
            Button { picking = true } label: { Label(t("mobile.image.library"), image: "image") }
            if UIImagePickerController.isSourceTypeAvailable(.camera) {
                Button { shooting = true } label: { Label(t("mobile.image.camera"), image: "camera") }
            }
        } label: {
            Icon("image", size: 20).foregroundStyle(Palette.muted).frame(width: 44, height: 52).contentShape(Rectangle())
        }
        .disabled(room <= 0)
        .accessibilityLabel(t("chat.addImage"))
        .photosPicker(isPresented: $picking, selection: $picked, maxSelectionCount: max(room, 1), matching: .images)
        .onChange(of: picked) { _, items in
            guard !items.isEmpty else { return }
            picked = []
            Task {
                for item in items.prefix(room) {
                    if let data = try? await item.loadTransferable(type: Data.self), let image = await model.addImage(data) {
                        images.append(image)
                    }
                }
            }
        }
        .fullScreenCover(isPresented: $shooting) {
            CameraPicker { data in
                Task { if let image = await model.addImage(data) { images.append(image) } }
            }
            .ignoresSafeArea()
        }
    }
}

/// The images waiting to go, each with a button to take it out.
struct DraftImages: View {
    @Environment(AppModel.self) private var model
    @Binding var images: [MessageImage]

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(images) { image in
                    Thumbnail(image: image, side: 56)
                        .overlay(alignment: .topTrailing) {
                            Button {
                                images.removeAll { $0.id == image.id }
                                model.images.remove(image)
                            } label: {
                                Icon("x", size: 10).foregroundStyle(.white).frame(width: 20, height: 20).background(.black.opacity(0.6), in: .circle)
                                    .frame(width: 32, height: 32).contentShape(Rectangle())
                            }
                            .accessibilityLabel(model.t("chat.removeImage"))
                            .offset(x: 8, y: -8)
                        }
                }
            }
            .padding(.horizontal, 16).padding(.top, 12)
        }
    }
}

/// The images sent with a message, under it; one opens full screen.
struct MessageImages: View {
    let images: [MessageImage]
    @State private var open: MessageImage?

    var body: some View {
        HStack(spacing: 6) {
            ForEach(images) { image in
                Button { open = image } label: { Thumbnail(image: image, side: images.count == 1 ? 160 : 88) }
                    .buttonStyle(.plain)
            }
        }
        .frame(maxWidth: .infinity, alignment: .trailing).padding(.leading, 48)
        .fullScreenCover(item: $open) { ImageViewer(image: $0) }
    }
}

/// A square of the image; a placeholder for one this phone doesn't have (sent from the computer).
struct Thumbnail: View {
    @Environment(AppModel.self) private var model
    let image: MessageImage
    let side: CGFloat

    var body: some View {
        Group {
            if let file = model.imageFile(image), let picture = UIImage(contentsOfFile: file.path) {
                Image(uiImage: picture).resizable().scaledToFill()
            } else {
                Icon("image", size: 22).foregroundStyle(Palette.dim).frame(maxWidth: .infinity, maxHeight: .infinity).background(Palette.raised)
            }
        }
        .frame(width: side, height: side).clipShape(.rect(cornerRadius: 10))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Palette.line))
        .accessibilityLabel(model.t("chat.image"))
    }
}

/// One image full screen: pinch to zoom, share or save it.
struct ImageViewer: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let image: MessageImage
    @State private var zoom: CGFloat = 1
    @GestureState private var pinch: CGFloat = 1

    var body: some View {
        let file = model.imageFile(image)
        NavigationStack {
            Group {
                if let file, let picture = UIImage(contentsOfFile: file.path) {
                    Image(uiImage: picture).resizable().scaledToFit().scaleEffect(zoom * pinch)
                        .gesture(MagnifyGesture().updating($pinch) { value, state, _ in state = value.magnification }
                            .onEnded { zoom = min(max(zoom * $0.magnification, 1), 5) })
                        .onTapGesture(count: 2) { withAnimation { zoom = zoom > 1 ? 1 : 2.5 } }
                } else {
                    Text(model.t("mobile.image.onComputer")).font(.app(15)).foregroundStyle(.white.opacity(0.7)).padding(32)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity).background(.black)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(model.t("mobile.done")) { dismiss() } }
                if let file {
                    ToolbarItem(placement: .primaryAction) {
                        ShareLink(item: file) { Icon("link") }.accessibilityLabel(model.t("mobile.image.share"))
                    }
                }
            }
            .toolbarBackground(.black, for: .navigationBar).toolbarColorScheme(.dark, for: .navigationBar)
        }
    }
}

/// The system camera, for one photo.
struct CameraPicker: UIViewControllerRepresentable {
    let taken: (Data) -> Void
    @Environment(\.dismiss) private var dismiss

    func makeUIViewController(context: Context) -> UIImagePickerController {
        let picker = UIImagePickerController()
        picker.sourceType = .camera
        picker.delegate = context.coordinator
        return picker
    }

    func updateUIViewController(_ picker: UIImagePickerController, context: Context) {}

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    final class Coordinator: NSObject, UIImagePickerControllerDelegate, UINavigationControllerDelegate {
        let parent: CameraPicker
        init(_ parent: CameraPicker) { self.parent = parent }

        func imagePickerController(_ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]) {
            if let photo = info[.originalImage] as? UIImage, let data = photo.jpegData(compressionQuality: 0.95) { parent.taken(data) }
            parent.dismiss()
        }

        func imagePickerControllerDidCancel(_ picker: UIImagePickerController) { parent.dismiss() }
    }
}
