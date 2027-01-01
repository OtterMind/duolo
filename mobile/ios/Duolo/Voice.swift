import AVFoundation
import DuoloKit
import Observation
import SwiftUI

/// 语音识别：录麦克风，16 kHz PCM 发给配对的 Duolo 服务器识别（和电脑端同一个接口），带上任务的热词和对话。
/// 长按确认后开始录，连服务器的同时先把声音存着，连上后一起发过去，开头说的话不会丢。
@MainActor @Observable
final class VoiceInput {
    enum Phase: Equatable { case idle, starting, listening }

    private(set) var phase = Phase.idle
    private(set) var text = ""
    private(set) var level: CGFloat = 0
    private(set) var startedAt = Date.now
    /// Still not connected a while after the microphone opened: the panel says the network is slow.
    private(set) var slow = false

    private var engine: AVAudioEngine?
    /// 录到的声音；连上服务器之前先攒在里面。
    private var feed: AsyncStream<Data>.Continuation?
    private var stream: VoiceStream?
    private var connection: Task<Void, Never>?
    private var final: String?
    /// The longest live result so far (see `VoiceTiming.heardLive`).
    private var longest = ""
    /// Failed to reach the server, or recognition failed midway.
    private var failure: AppError?
    /// 已经松手，在等最终结果。
    private var stopping = false
    /// 不会再有结果了。
    private var ended = false
    /// 识别完按这些名字改正拆开说的词。
    private var hints = VoiceHints()
    private var finished: CheckedContinuation<Void, Never>?
    /// 还按着的时候连不上服务器。
    private var failed: (AppError) -> Void = { _ in }
    /// 第几次录音；上一次留下的回调对不上就不理。
    private var generation = 0


    /// Returns once the microphone is on; connecting happens meanwhile (with the connection `warm` has ready, if any).
    /// Calls `failed` on an error that trying again won't fix while the user is still talking.
    func start(server: URL, token: String, warm: VoiceWarmer, hints: VoiceHints, failed: @escaping (AppError) -> Void) async throws {
        guard phase == .idle else { return }
        phase = .starting
        generation += 1
        text = ""
        longest = ""
        level = 0
        final = nil
        failure = nil
        stopping = false
        ended = false
        self.hints = hints
        self.failed = failed
        let sessionGeneration = generation
        let allowed = await AVAudioApplication.requestRecordPermission()
        guard generation == sessionGeneration, phase == .starting else { return }
        guard allowed else {
            reset()
            throw AppError("voicePermission")
        }
        let (pcm, feed) = AsyncStream<Data>.makeStream()
        do {
            try await Self.activate()
            guard generation == sessionGeneration, phase == .starting else { return }
            try listen(feed)
        } catch {
            reset()
            throw error
        }
        self.feed = feed
        phase = .listening
        startedAt = .now
        connection = Task { await connect(server: server, token: token, warm: warm, pcm: pcm) }
    }

    private func connect(server: URL, token: String, warm: VoiceWarmer, pcm: AsyncStream<Data>) async {
        let clock = ContinuousClock()
        let opened = clock.now
        let slowly = Task { [weak self] in
            try? await Task.sleep(for: VoiceTiming.slowAfter)
            guard let self, !Task.isCancelled, self.phase == .listening, self.stream == nil else { return }
            self.slow = true
        }
        defer { slowly.cancel() }
        var ready = warm.take(server: server, token: token)
        while ready == nil {
            do {
                ready = try await VoiceStream.connect(server: server, token: token)
            } catch {
                guard phase == .listening, !Task.isCancelled else { return }
                let error = error as? AppError ?? AppError("voiceOffline")
                // Slow or briefly broken network: keep trying while the sound piles up, to be sent once connected;
                // also after the user has finished, until `giveUpAfter`.
                if error.code == "voiceOffline", clock.now - opened < VoiceTiming.giveUpAfter {
                    try? await Task.sleep(for: VoiceTiming.retry)
                    guard phase == .listening, !Task.isCancelled else { return }
                    continue
                }
                failure = error
                if stopping {
                    complete()
                } else {
                    reset()
                    failed(error)
                }
                return
            }
        }
        guard let stream = ready, phase == .listening, !Task.isCancelled else {
            ready?.cancel()
            return
        }
        self.stream = stream
        slow = false
        stream.begin(hints)
        let generation = generation
        Task { [weak self] in
            for await event in stream.events {
                guard self?.generation == generation else { return }
                self?.receive(event)
            }
            if self?.generation == generation { self?.complete() }
        }
        // 先发连上之前攒下的，再接着发；松手后告诉服务器说完了。
        for await chunk in pcm { stream.send(chunk) }
        if phase == .listening { stream.stop() }
    }

    private func receive(_ event: VoiceStream.Event) {
        switch event {
        case .partial(let said):
            text = said
            if said.count > longest.count { longest = said }
        case .final(let said):
            text = said
            final = said
            complete()
        case .failed(let error):
            failure = error
            complete()
        }
    }

    /// Setting the audio session up and letting it go can block a while (not on the main thread, Apple says); they go in
    /// order on their own queue, so letting go after one recording never lands after the next one set it up.
    private nonisolated static let audioSession = DispatchQueue(label: "io.duolo.voice.session")

    private nonisolated static func activate() async throws {
        try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, Error>) in
            audioSession.async {
                do {
                    let session = AVAudioSession.sharedInstance()
                    // With Bluetooth headphones on, their microphone.
                    let bluetooth: AVAudioSession.CategoryOptions =
                        if #available(iOS 26, *) { .allowBluetoothHFP } else { .allowBluetooth }
                    try session.setCategory(.record, mode: .measurement, options: [.duckOthers, bluetooth])
                    try session.setActive(true, options: .notifyOthersOnDeactivation)
                    done.resume()
                } catch {
                    done.resume(throwing: error)
                }
            }
        }
    }

    private nonisolated static func deactivate() {
        audioSession.async { try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation) }
    }

    private func listen(_ feed: AsyncStream<Data>.Continuation) throws {
        let engine = AVAudioEngine()
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0,
            let target = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000, channels: 1, interleaved: true),
            let converter = AVAudioConverter(from: format, to: target)
        else { throw AppError("voicePermission") }
        Self.tap(input, format: format, converter: converter, target: target, feed: feed) { [weak self] value in
            Task { @MainActor in self?.level = value }
        }
        engine.prepare()
        try engine.start()
        self.engine = engine
    }

    /// 在音频线程上被调用，不能带主线程隔离。
    private nonisolated static func tap(
        _ input: AVAudioInputNode, format: AVAudioFormat, converter: AVAudioConverter, target: AVAudioFormat,
        feed: AsyncStream<Data>.Continuation, level: @escaping @Sendable (CGFloat) -> Void
    ) {
        nonisolated(unsafe) let converter = converter
        // 每块约 100 毫秒，按下后很快就有声音进来。
        let size = AVAudioFrameCount(format.sampleRate / 10)
        input.installTap(onBus: 0, bufferSize: size, format: format) { buffer, _ in
            if let samples = buffer.floatChannelData?[0], buffer.frameLength > 0 {
                var sum: Float = 0
                for i in 0..<Int(buffer.frameLength) { sum += samples[i] * samples[i] }
                level(CGFloat(min(1, sqrt(sum / Float(buffer.frameLength)) * 12)))
            }
            let capacity = AVAudioFrameCount(Double(buffer.frameLength) * target.sampleRate / format.sampleRate) + 32
            guard let out = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else { return }
            nonisolated(unsafe) var fed = false
            var error: NSError?
            converter.convert(to: out, error: &error) { _, status in
                if fed {
                    status.pointee = .noDataNow
                    return nil
                }
                fed = true
                status.pointee = .haveData
                return buffer
            }
            guard error == nil, out.frameLength > 0, let pcm = out.int16ChannelData?[0] else { return }
            feed.yield(Data(bytes: pcm, count: Int(out.frameLength) * MemoryLayout<Int16>.size))
        }
    }

    /// 停止录音，等服务器的最终结果。连不上服务器时抛出原因。
    func stop() async throws -> String {
        guard phase == .listening else {
            reset()
            return ""
        }
        stopping = true
        engine?.stop()
        engine?.inputNode.removeTap(onBus: 0)
        feed?.finish()
        if !ended {
            await withCheckedContinuation { c in
                finished = c
                let sessionGeneration = generation
                let wait = VoiceTiming.finalWait(heard: !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                Task {
                    try? await Task.sleep(for: wait)
                    if generation == sessionGeneration { complete() }
                }
            }
        }
        let heard = final ?? VoiceTiming.heardLive(latest: text, longest: longest)
        let said = hints.fixNames(heard.trimmingCharacters(in: .whitespacesAndNewlines))
        // Never connected: what was said couldn't be recognized.
        let failure = failure ?? (stream == nil ? AppError("voiceOffline") : nil)
        reset()
        if said.isEmpty, let failure { throw failure }
        return said
    }

    func cancel() {
        complete()
        reset()
    }

    private func complete() {
        ended = true
        finished?.resume()
        finished = nil
    }

    private func reset() {
        generation += 1
        engine?.stop()
        engine?.inputNode.removeTap(onBus: 0)
        feed?.finish()
        connection?.cancel()
        stream?.cancel()
        engine = nil
        feed = nil
        connection = nil
        stream = nil
        phase = .idle
        level = 0
        slow = false
        Self.deactivate()
    }
}

/// 一次语音输入：从按下到说完。
@MainActor @Observable
final class VoiceSession {
    enum Target { case send, edit, cancel }

    let input = VoiceInput()
    private(set) var visible = false
    /// 点一下（或读屏）开始的：一直听，用面板上的按钮结束。
    private(set) var handsFree = false
    var target = Target.send
    private var finishing = false
    private var done: (String, Bool) -> Void = { _, _ in }

    /// 按住不到这么久、又什么都没听到的，算误触，不提示"没有识别到内容"。
    private static let brief: TimeInterval = 1

    func begin(_ model: AppModel, done: @escaping (_ text: String, _ edit: Bool) -> Void) {
        guard !visible, model.overview?.voice.disabled != true else { return }
        finishing = false
        self.done = done
        target = .send
        handsFree = false
        guard let route = model.voiceRoute() else {
            model.problem = .unauthorized
            return
        }
        visible = true
        UIImpactFeedbackGenerator(style: .medium).impactOccurred()
        let hints = model.voiceHints()
        Task {
            // 还没开始就已经松手取消了。
            guard visible else { return }
            do {
                try await input.start(server: route.server, token: route.token, warm: model.voiceWarmer, hints: hints) { [weak self] error in
                    self?.visible = false
                    model.problem = error
                }
            } catch {
                visible = false
                model.problem = error as? AppError ?? AppError("voiceFailed")
            }
        }
    }

    func disable() {
        guard visible else { return }
        visible = false
        input.cancel()
    }

    func keepListening() {
        guard visible else { return }
        handsFree = true
        target = .send
    }

    func finish(_ target: Target, _ model: AppModel) {
        guard visible, !finishing else { return }
        guard target != .cancel else {
            input.cancel()
            visible = false
            return
        }
        finishing = true
        Task {
            let listened = input.phase == .listening ? Date.now.timeIntervalSince(input.startedAt) : 0
            do {
                let text = try await input.stop()
                guard visible, model.overview?.voice.disabled != true else { return }
                visible = false
                if !text.isEmpty {
                    done(text, target == .edit)
                } else if listened >= Self.brief {
                    model.problem = AppError("nothingRecognized")
                }
            } catch {
                visible = false
                model.problem = error as? AppError ?? AppError("voiceFailed")
            }
        }
    }
}

/// 语音输入的按钮。点一下开始一直听，用面板上的按钮取消、先改或发送，手松开也不会发出去；
/// 也可以按住说话：松开发送，上滑先改，左滑取消。
struct VoiceButton: View {
    @Environment(AppModel.self) private var model
    /// 实心圆底（浅色主题黑底白图标，深色反过来），首页底部的输入条用，要一眼看到能说话。
    var prominent = false
    /// 说完的话；`edit` 为真时先放进输入框。
    let done: (_ text: String, _ edit: Bool) -> Void

    /// 点一下：开始一直听。
    private func listen() {
        guard !model.voice.visible else { return }
        model.voice.begin(model, done: done)
        model.voice.keepListening()
    }

    var body: some View {
        if model.overview?.voice.disabled != true { microphone }
    }

    private var microphone: some View {
        Icon("mic", size: prominent ? 18 : 22)
            .onAppear { model.voiceButton(shown: true) }
            .onDisappear { model.voiceButton(shown: false) }
            .foregroundStyle(prominent ? Palette.bg : Palette.text)
            .frame(width: prominent ? 36 : 44, height: prominent ? 36 : 44)
            .background(prominent ? Palette.text : .clear, in: .circle)
            .frame(width: 44, height: 44)
            .contentShape(Circle())
            .overlay {
                VoicePress(
                    tap: listen,
                    begin: {
                        guard !model.voice.visible else { return false }
                        model.voice.begin(model, done: done)
                        return model.voice.visible
                    },
                    move: { next in
                        if next != model.voice.target {
                            model.voice.target = next
                            UISelectionFeedbackGenerator().selectionChanged()
                        }
                    },
                    finish: { target in model.voice.finish(target, model) }
                )
                .accessibilityHidden(true)
            }
            .accessibilityElement()
            .accessibilityLabel(model.t("mobile.voice.input"))
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { listen() }
    }
}

/// 由系统区分轻点和长按：轻点只开始听，开始长按前滑动、系统中断都不能触发发送。
private struct VoicePress: UIViewRepresentable {
    let tap: () -> Void
    let begin: () -> Bool
    let move: (VoiceSession.Target) -> Void
    let finish: (VoiceSession.Target) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> UIView {
        let view = TouchArea()
        let hold = UILongPressGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.hold(_:)))
        hold.minimumPressDuration = 0.3
        hold.allowableMovement = 12
        let tap = UITapGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.tapped))
        tap.require(toFail: hold)
        view.addGestureRecognizer(hold)
        view.addGestureRecognizer(tap)
        return view
    }

    func updateUIView(_ view: UIView, context: Context) { context.coordinator.press = self }
    static func dismantleUIView(_ view: UIView, coordinator: Coordinator) { coordinator.cancel() }

    private final class TouchArea: UIView {
        override func point(inside point: CGPoint, with event: UIEvent?) -> Bool {
            UIBezierPath(ovalIn: bounds).contains(point)
        }
    }

    @MainActor final class Coordinator: NSObject {
        var press: VoicePress
        var origin: CGPoint?
        init(_ press: VoicePress) { self.press = press }

        @objc func tapped() { press.tap() }

        func cancel() {
            guard origin != nil else { return }
            origin = nil
            press.finish(.cancel)
        }

        @objc func hold(_ gesture: UILongPressGestureRecognizer) {
            let point = gesture.location(in: gesture.view?.window)
            switch gesture.state {
            case .began:
                if press.begin() { origin = point }
            case .changed, .ended:
                guard let origin else { return }
                let target: VoiceSession.Target = point.y < origin.y - 70 ? .edit : point.x < origin.x - 70 ? .cancel : .send
                if gesture.state == .ended {
                    self.origin = nil
                    press.finish(target)
                } else {
                    press.move(target)
                }
            case .cancelled, .failed: cancel()
            default: break
            }
        }
    }
}

/// 说话时的面板，从底部升起；背后的内容不压暗，边看边答。只放说出来的字、音量、时长和一行操作说明。
struct VoiceOverlay: View {
    @Environment(AppModel.self) private var model

    private var voice: VoiceInput { model.voice.input }
    private var target: VoiceSession.Target { model.voice.target }

    private func finish(_ target: VoiceSession.Target) { model.voice.finish(target, model) }

    var body: some View {
        if model.voice.visible {
            VStack {
                Spacer()
                VStack(alignment: .leading, spacing: 20) {
                    Text(voice.text.isEmpty ? model.t(voice.slow ? "mobile.voice.connecting" : "mobile.voice.listening") : voice.text)
                        .font(.app(17)).foregroundStyle(voice.text.isEmpty || target == .cancel ? Palette.muted : Palette.text)
                        .strikethrough(target == .cancel && !voice.text.isEmpty)
                        .frame(maxWidth: .infinity, minHeight: 60, alignment: .topLeading)
                    if model.voice.handsFree { buttons } else { status }
                }
                .padding(24)
                .background(Palette.raised, in: UnevenRoundedRectangle(topLeadingRadius: 24, topTrailingRadius: 24))
                .background(Palette.raised.ignoresSafeArea(edges: .bottom).padding(.top, 40))
                .readable()
            }
            .foregroundStyle(Palette.text)
            // 按住的时候手指还在下面的按钮上，面板不接触摸。
            .allowsHitTesting(model.voice.handsFree)
            .transition(.move(edge: .bottom))
        }
    }

    /// 按住时：音量、时长，和一行说明；滑到修改或取消时这一行变色。
    private var status: some View {
        let t = model.t
        let (text, color): (String, Color) =
            switch target {
            case .send: (t("mobile.voice.gestures"), Palette.muted)
            case .edit: (t("mobile.voice.releaseEdit"), Palette.greenText)
            case .cancel: (t("mobile.voice.releaseCancel"), Palette.bad)
            }
        return HStack(spacing: 12) {
            LevelBars(level: voice.level, color: target == .cancel ? Palette.bad : Palette.green)
            clock
            Spacer(minLength: 8)
            Text(text).font(.app(14, target == .send ? .regular : .semibold, relativeTo: .subheadline)).foregroundStyle(color)
        }
    }

    private var buttons: some View {
        let t = model.t
        return HStack(spacing: 12) {
            IconButton(icon: "x", label: t("common.cancel")) { finish(.cancel) }
            LevelBars(level: voice.level, color: Palette.green)
            clock
            Spacer()
            IconButton(icon: "pencil", label: t("mobile.voice.edit")) { finish(.edit) }
            Button { finish(.send) } label: {
                Icon("arrow-up", size: 24).foregroundStyle(Palette.onGreen).frame(width: 56, height: 56).background(Palette.green, in: .circle)
            }
            .accessibilityLabel(t("mobile.send"))
        }
    }

    @ViewBuilder private var clock: some View {
        if voice.phase == .listening {
            Text(timerInterval: voice.startedAt...voice.startedAt.addingTimeInterval(3600), countsDown: false)
                .font(.app(14, relativeTo: .subheadline)).monospacedDigit().foregroundStyle(Palette.muted)
        }
    }
}

/// 几根随音量起伏的竖条：看得出麦克风在录。
private struct LevelBars: View {
    let level: CGFloat
    let color: Color

    private static let shape: [CGFloat] = [0.5, 0.8, 1, 0.7, 0.4]

    var body: some View {
        HStack(spacing: 3) {
            ForEach(Self.shape.indices, id: \.self) { i in
                Capsule().fill(color).frame(width: 3, height: 4 + 16 * level * Self.shape[i])
            }
        }
        .frame(height: 20)
        .animation(.easeOut(duration: 0.1), value: level)
        .accessibilityHidden(true)
    }
}
