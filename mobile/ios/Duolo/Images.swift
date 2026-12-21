import AVFoundation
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

    var body: some View {
        let t = model.t
        Menu {
            Button { picking = true } label: { Label(t("mobile.image.library"), image: "image") }
            if ImagePicking.hasCamera {
                Button { shooting = true } label: { Label(t("mobile.image.camera"), image: "camera") }
            }
        } label: {
            Icon("image", size: 20).foregroundStyle(Palette.muted).frame(width: 44, height: 52).contentShape(Rectangle())
        }
        .disabled(ImagePicking.room(images, model) <= 0)
        .accessibilityLabel(t("chat.addImage"))
        .modifier(ImagePicking(images: $images, picking: $picking, shooting: $shooting))
    }
}

/// Picks photos or takes one for a message: `picking` shows the library, `shooting` the camera. Used by the image button and
/// by the apps button (Duolo Bot's, a task's), where the photos come first (over it, closing it once some are picked: `taken`).
struct ImagePicking: ViewModifier {
    @Environment(AppModel.self) private var model
    @Binding var images: [MessageImage]
    @Binding var picking: Bool
    @Binding var shooting: Bool
    /// Some were picked or one was taken; they are still being made ready.
    var taken: () -> Void = {}
    @State private var cameraReady = false
    @State private var cameraDenied = false
    @State private var picked: [PhotosPickerItem] = []

    static var hasCamera: Bool { UIImagePickerController.isSourceTypeAvailable(.camera) }

    /// How many more may go with the message.
    @MainActor static func room(_ images: [MessageImage], _ model: AppModel) -> Int {
        MessageImage.max - images.count - model.preparingImages
    }

    func body(content: Content) -> some View {
        let room = Self.room(images, model)
        content
            .photosPicker(isPresented: $picking, selection: $picked, maxSelectionCount: max(room, 1), matching: .images)
            .onChange(of: picked) { _, items in
                guard !items.isEmpty else { return }
                picked = []
                let chosen = Array(items.prefix(max(room, 0)))
                // Their places are kept, and the message waits, until they are ready.
                model.preparingImages += chosen.count
                taken()
                Task {
                    for item in chosen {
                        if let data = try? await item.loadTransferable(type: Data.self), let image = await model.addImage(data, draft: images) {
                            images.append(image)
                        }
                        model.preparingImages -= 1
                    }
                }
            }
            .onChange(of: shooting) { _, requested in
                guard requested else { return }
                shooting = false
                Task {
                    cameraReady = await AVCaptureDevice.requestAccess(for: .video)
                    cameraDenied = !cameraReady
                }
            }
            .alert(model.t("access.camera"), isPresented: $cameraDenied) {
                Button(model.t("mobile.openSettings")) { openAppSettings() }
                Button(model.t("common.cancel"), role: .cancel) {}
            } message: { Text(model.t("mobile.perm.camera")) }
            .fullScreenCover(isPresented: $cameraReady) {
                CameraPicker { data in
                    model.preparingImages += 1
                    taken()
                    Task {
                        if let image = await model.addImage(data, draft: images) { images.append(image) }
                        model.preparingImages -= 1
                    }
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
                ForEach(0..<model.preparingImages, id: \.self) { _ in
                    ProgressView().frame(width: 56, height: 56).background(Palette.raised, in: .rect(cornerRadius: 10))
                }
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
        // Up to three a row: all nine of a message fit on a phone, each to open.
        let columns = Array(repeating: GridItem(.fixed(images.count == 1 ? 160 : 88), spacing: 6), count: min(images.count, 3))
        LazyVGrid(columns: columns, alignment: .trailing, spacing: 6) {
            ForEach(images) { image in
                Button { open = image } label: { Thumbnail(image: image, side: images.count == 1 ? 160 : 88) }
                    .buttonStyle(.plain)
            }
        }
        .frame(maxWidth: .infinity, alignment: .trailing).padding(.leading, 48)
        .fullScreenCover(item: $open) { picked in
            ImageViewer(images: images, initial: picked.id)
                .presentationBackground(.clear)
        }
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

/// Full-screen image viewer: swipe between images, pinch or double-tap to zoom, pan while zoomed, swipe down to close.
struct ImageViewer: View {
    private enum DragAxis {
        case horizontal, vertical
    }

    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let images: [MessageImage]
    @State private var current: String
    /// Cached URL for the currently shown image so drag frames never hit disk in `body`.
    @State private var currentFile: URL?
    @State private var zoomed = false
    @State private var dismissOffset: CGFloat = 0
    @State private var lockedAxis: DragAxis?

    init(images: [MessageImage], initial: String) {
        self.images = images
        _current = State(initialValue: initial)
    }

    private var currentIndex: Int { images.firstIndex { $0.id == current } ?? 0 }
    private var currentImage: MessageImage? { images.indices.contains(currentIndex) ? images[currentIndex] : images.first }
    private var backdropOpacity: Double { max(0.2, 1 - Double(abs(dismissOffset)) / 320) }

    var body: some View {
        NavigationStack {
            ZStack {
                Color.black.opacity(backdropOpacity).ignoresSafeArea()
                TabView(selection: $current) {
                    ForEach(images) { item in
                        ZoomableImage(image: item, active: item.id == current, zoomed: $zoomed)
                            .tag(item.id)
                    }
                }
                .tabViewStyle(.page(indexDisplayMode: .never))
                // A zoomed image takes one-finger drags to pan.
                .scrollDisabled(zoomed)
                .offset(y: dismissOffset)
                .simultaneousGesture(
                    DragGesture(minimumDistance: 14)
                        .onChanged { value in
                            if zoomed {
                                if dismissOffset != 0 { dismissOffset = 0 }
                                lockedAxis = nil
                                return
                            }
                            let dy = value.translation.height
                            let dx = value.translation.width
                            if lockedAxis == nil {
                                if dy > 0 && abs(dy) > abs(dx) * 1.3 {
                                    lockedAxis = .vertical
                                } else if abs(dx) > 10 || dy < -10 {
                                    lockedAxis = .horizontal
                                }
                            }
                            if lockedAxis == .vertical {
                                dismissOffset = max(0, dy)
                            }
                        }
                        .onEnded { value in
                            let wasVertical = lockedAxis == .vertical
                            lockedAxis = nil
                            guard wasVertical && dismissOffset > 0 else { return }
                            if dismissOffset > 100 || value.predictedEndTranslation.height > 200 {
                                dismiss()
                            } else {
                                withAnimation(.snappy(duration: 0.25)) { dismissOffset = 0 }
                            }
                        }
                )
            }
            .onChange(of: current) {
                zoomed = false
                dismissOffset = 0
                lockedAxis = nil
            }
            .onChange(of: zoomed) { _, now in
                if now {
                    dismissOffset = 0
                    lockedAxis = nil
                }
            }
            .task(id: current) { currentFile = currentImage.flatMap { model.imageFile($0) } }
            .navigationTitle(images.count > 1 ? "\(currentIndex + 1) / \(images.count)" : "")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(model.t("mobile.done")) { dismiss() } }
                if let file = currentFile {
                    ToolbarItem(placement: .primaryAction) {
                        ShareLink(item: file) { Icon("link") }.accessibilityLabel(model.t("mobile.image.share"))
                    }
                }
            }
            .toolbarBackground(.black.opacity(backdropOpacity), for: .navigationBar).toolbarColorScheme(.dark, for: .navigationBar)
        }
    }
}

/// One zoomable, pannable image inside `ImageViewer`.
private struct ZoomableImage: View {
    private enum LoadedImage {
        case loading
        case ready(UIImage)
        case missing
    }

    @Environment(AppModel.self) private var model
    let image: MessageImage
    let active: Bool
    @Binding var zoomed: Bool
    @State private var loaded = LoadedImage.loading
    @State private var zoom: CGFloat = 1
    @GestureState private var pinch: CGFloat = 1
    @State private var pan: CGSize = .zero
    @GestureState private var drag: CGSize = .zero

    /// Max pan offset along each axis so a fitted, scaled image never drifts past the viewport edges.
    private static func panBounds(imageSize: CGSize, viewport: CGSize, scale: CGFloat) -> CGSize {
        guard imageSize.width > 0, imageSize.height > 0, viewport.width > 0, viewport.height > 0 else { return .zero }
        let fit = min(viewport.width / imageSize.width, viewport.height / imageSize.height)
        let fittedW = imageSize.width * fit
        let fittedH = imageSize.height * fit
        return CGSize(
            width: max(0, (fittedW * scale - viewport.width) / 2),
            height: max(0, (fittedH * scale - viewport.height) / 2)
        )
    }

    private static func clamped(_ offset: CGSize, to bounds: CGSize) -> CGSize {
        CGSize(
            width: min(max(offset.width, -bounds.width), bounds.width),
            height: min(max(offset.height, -bounds.height), bounds.height)
        )
    }

    var body: some View {
        GeometryReader { box in
            Group {
                switch loaded {
                case .ready(let picture):
                    let scale = min(max(zoom * pinch, 1), 5)
                    let bounds = Self.panBounds(imageSize: picture.size, viewport: box.size, scale: scale)
                    let offset = Self.clamped(
                        CGSize(width: pan.width + drag.width, height: pan.height + drag.height),
                        to: bounds
                    )
                    let magnify = MagnifyGesture()
                        .updating($pinch) { value, state, _ in state = value.magnification }
                        .onEnded { value in
                            let next = min(max(zoom * value.magnification, 1), 5)
                            zoom = next <= 1.01 ? 1 : next
                            let nextBounds = Self.panBounds(imageSize: picture.size, viewport: box.size, scale: zoom)
                            pan = zoom <= 1 ? .zero : Self.clamped(pan, to: nextBounds)
                            zoomed = zoom > 1
                        }
                    let move = DragGesture(minimumDistance: 6)
                        .updating($drag) { value, state, _ in state = value.translation }
                        .onEnded { value in
                            let endBounds = Self.panBounds(imageSize: picture.size, viewport: box.size, scale: zoom)
                            pan = Self.clamped(
                                CGSize(width: pan.width + value.translation.width, height: pan.height + value.translation.height),
                                to: endBounds
                            )
                        }
                    Image(uiImage: picture).resizable().scaledToFit()
                        .scaleEffect(scale)
                        .offset(offset)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .contentShape(Rectangle())
                        .gesture(magnify)
                        // Pan only while zoomed in (the pager stops turning then); alongside the pinch so two fingers
                        // still zoom. At 1x a one-finger swipe goes to the pager.
                        .simultaneousGesture(move, including: zoom > 1 ? .all : .subviews)
                        .onTapGesture(count: 2) {
                            withAnimation(.snappy(duration: 0.25)) {
                                if zoom > 1 {
                                    zoom = 1
                                    pan = .zero
                                } else {
                                    zoom = 2.5
                                }
                                zoomed = zoom > 1
                            }
                        }
                    // Re-clamp stored pan when the viewport size changes (orientation or multitasking resize).
                    .onChange(of: box.size) { _, newSize in
                        let nextBounds = Self.panBounds(imageSize: picture.size, viewport: newSize, scale: zoom)
                        pan = Self.clamped(pan, to: nextBounds)
                    }
                case .missing:
                    Text(model.t("mobile.image.onComputer")).font(.app(15)).foregroundStyle(.white.opacity(0.7)).padding(32)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                case .loading:
                    Color.clear.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        }
        // Load once per image ID off the main thread so dragging never hits disk or re-decodes in `body`.
        .task(id: image.id) {
            guard let url = model.imageFile(image) else {
                loaded = .missing
                return
            }
            let picture = await Task.detached(priority: .userInitiated) { UIImage(contentsOfFile: url.path) }.value
            if !Task.isCancelled {
                loaded = picture.map(LoadedImage.ready) ?? .missing
            }
        }
        .onChange(of: pinch) { _, currentPinch in
            if active {
                zoomed = (zoom * currentPinch) > 1.001 || currentPinch != 1
            }
        }
        .onChange(of: active) { _, now in
            if !now {
                zoom = 1
                pan = .zero
            }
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
