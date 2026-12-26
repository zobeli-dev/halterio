import AVFoundation
import SwiftUI

/// Scan the host's QR code (or paste its link, or type its code), confirm the
/// computer's name and key, then wait while the person at the computer
/// approves this phone. A link opened from elsewhere (another app, a
/// transcript, one held while the app was locked) shows the same
/// confirmation and never pairs by itself (M-02).
struct PairFlow: View {
    var uri: String?

    enum Step: Equatable {
        case scan
        case code
        /// The computer's name and key first; pairing only on Pair (M-02).
        case confirm(PairingOffer, uri: String)
        case offer(PairingOffer, uri: String)
        case typed(PairingCode, address: String)
    }

    @Environment(\.dismiss) private var dismiss
    @State private var step = Step.scan
    @State private var scanError: String?

    var body: some View {
        ZStack {
            switch step {
            case .scan:
                ScanStep(error: scanError, scanned: read) {
                    step = .code
                } close: {
                    dismiss()
                }
            case .code:
                CodeStep { code, address in
                    step = .typed(code, address: address)
                } back: {
                    step = .scan
                }
            case let .confirm(offer, uri):
                ConfirmStep(offer: offer) {
                    step = .offer(offer, uri: uri)
                } cancel: {
                    dismiss()
                }
            case let .offer(offer, uri):
                PairingStep(target: .offer(offer, uri: uri)) { dismiss() } retry: { step = .scan }
            case let .typed(code, address):
                PairingStep(target: .code(code, address: address)) { dismiss() } retry: { step = .code }
            }
        }
        .animation(.easeInOut(duration: 0.2), value: step)
        .onAppear {
            if let uri { read(uri) }
        }
    }

    private func read(_ text: String) {
        switch PairingOffer.start(text) {
        case let .confirm(offer, uri):
            scanError = nil
            step = .confirm(offer, uri: uri)
        case let .refused(message):
            scanError = message
        }
    }
}

/// M-02: which computer this link pairs with, before anything is sent to it.
private struct ConfirmStep: View {
    var offer: PairingOffer
    var pair: () -> Void
    var cancel: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            Spacer()
            ZStack {
                RoundedRectangle(cornerRadius: 28, style: .continuous)
                    .fill(Palette.panel)
                    .frame(width: 96, height: 96)
                    .overlay(RoundedRectangle(cornerRadius: 28, style: .continuous).strokeBorder(Palette.edge))
                Image(systemName: "desktopcomputer").font(.system(size: 38))
            }
            Text("Pair with \(offer.name)?")
                .font(.ui(24, .bold)).multilineTextAlignment(.center).padding(.top, 22).padding(.horizontal, 24)
            Text("Pair only if you started pairing on this computer yourself. It will be able to see and run what this phone sends it.")
                .font(.ui(15))
                .foregroundStyle(Palette.muted)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 30)
                .padding(.top, 8)
            if let key = try? fingerprint(publicKey: offer.hostKey) {
                Text(key)
                    .font(.uiMono(20, .semibold))
                    .padding(.horizontal, 18)
                    .padding(.vertical, 12)
                    .background(Palette.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .padding(.top, 20)
                Text("Check that the computer shows the same key under Remote access.")
                    .font(.ui(12.5)).foregroundStyle(Palette.faint).multilineTextAlignment(.center).padding(.top, 8)
            }
            Spacer()
            Button("Pair", action: pair)
                .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 50, expand: true))
                .padding(.bottom, 10)
            Button("Cancel", action: cancel)
                .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 50, expand: true))
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 12)
        .foregroundStyle(Palette.text)
        .background(Palette.canvas.ignoresSafeArea())
    }
}

private struct ScanStep: View {
    var error: String?
    var scanned: (String) -> Void
    var enterCode: () -> Void
    var close: () -> Void

    @State private var authorization = AVCaptureDevice.authorizationStatus(for: .video)

    var body: some View {
        ZStack {
            RadialGradient(colors: [Color(hex: 0x3B3E4F), Color(hex: 0x2B2D39), Color(hex: 0x21222C)], center: .init(x: 0.5, y: 0.4), startRadius: 0, endRadius: 520)
                .ignoresSafeArea()
            if authorization == .authorized {
                QRScanner(onCode: scanned).ignoresSafeArea()
                Color.black.opacity(0.25).ignoresSafeArea()
            }
            VStack(spacing: 0) {
                HStack {
                    GlassIconButton(systemImage: "xmark", label: "Close", tint: .panel, action: close)
                    Spacer()
                }
                .padding(.horizontal, 12)
                VStack(spacing: 10) {
                    Text("Pair a computer").font(.ui(26, .bold))
                    Text("On the computer, open **Settings → Remote access → Start pairing**, or run")
                        .font(.ui(15))
                        .foregroundStyle(Color(hex: 0xCFD2E2))
                        .multilineTextAlignment(.center)
                    Text("halterio remote pair")
                        .font(.uiMono(13.5, .medium))
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(Color.black.opacity(0.35), in: RoundedRectangle(cornerRadius: 6))
                        .textSelection(.enabled)
                }
                .padding(.horizontal, 30)
                .padding(.top, 20)

                Spacer()
                Viewfinder()
                    .frame(width: 250, height: 250)
                    .overlay {
                        if authorization == .denied || authorization == .restricted {
                            Text("Camera access is off. Allow it in Settings, or enter the code.")
                                .font(.ui(14))
                                .multilineTextAlignment(.center)
                                .foregroundStyle(Palette.muted)
                                .padding(30)
                        } else if !QRScanner.isAvailable {
                            Text("No camera here. Enter the code instead.")
                                .font(.ui(14))
                                .multilineTextAlignment(.center)
                                .foregroundStyle(Palette.muted)
                                .padding(30)
                        }
                    }
                Spacer()

                VStack(spacing: 14) {
                    Text(error ?? "The code works once and expires in 5 minutes.")
                        .font(.ui(13, .medium))
                        .foregroundStyle(error == nil ? Color(hex: 0xBBBFD2) : Palette.danger)
                        .multilineTextAlignment(.center)
                        .padding(.horizontal, 30)
                    Button {
                        if let text = UIPasteboard.general.string { scanned(text) }
                    } label: {
                        Label("Paste pairing link", systemImage: "doc.on.clipboard")
                            .font(.ui(14, .medium))
                            .foregroundStyle(Color(hex: 0xCFD2E2))
                    }
                    Button("Enter code instead", action: enterCode)
                        .font(.ui(15.5, .semibold))
                        .foregroundStyle(Palette.text)
                        .padding(.horizontal, 26)
                        .frame(height: 50)
                        .matteGlass(.panel, in: Capsule())
                }
                .padding(.bottom, 24)
            }
        }
        .foregroundStyle(Palette.text)
        .task {
            if authorization == .notDetermined, QRScanner.isAvailable {
                let granted = await AVCaptureDevice.requestAccess(for: .video)
                authorization = granted ? .authorized : .denied
            }
        }
    }
}

private struct Viewfinder: View {
    var body: some View {
        ZStack {
            ForEach(0 ..< 4, id: \.self) { corner in
                ViewfinderCorner()
                    .stroke(Palette.text, style: StrokeStyle(lineWidth: 4, lineCap: .round))
                    .frame(width: 44, height: 44)
                    .rotationEffect(.degrees(Double(corner) * 90))
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: [.topLeading, .topTrailing, .bottomTrailing, .bottomLeading][corner])
            }
        }
        .accessibilityHidden(true)
    }
}

private struct ViewfinderCorner: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        path.move(to: CGPoint(x: rect.minX, y: rect.maxY))
        path.addLine(to: CGPoint(x: rect.minX, y: rect.minY + 18))
        path.addQuadCurve(to: CGPoint(x: rect.minX + 18, y: rect.minY), control: CGPoint(x: rect.minX, y: rect.minY))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.minY))
        return path
    }
}

private struct CodeStep: View {
    var submit: (PairingCode, String) -> Void
    var back: () -> Void

    @State private var code = ""
    @State private var address = ""
    @FocusState private var focus: Field?
    enum Field { case code, address }

    private var parsed: PairingCode? { PairingCode.parse(code) }
    private var addressValid: Bool { PairingOffer.validAddress(address.trimmingCharacters(in: .whitespaces)) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                GlassIconButton(systemImage: "chevron.left", label: "Back", tint: .panel, action: back)
                Spacer()
            }
            .padding(.horizontal, 12)
            Text("Enter the code").font(.ui(26, .bold)).padding(.horizontal, 22).padding(.top, 12)
            Text("The computer shows a 12-character code under its QR code.")
                .font(.ui(15)).foregroundStyle(Palette.muted)
                .padding(.horizontal, 22).padding(.top, 6)

            TextField("XXXX-XXXX-XXXX", text: $code)
                .font(.uiMono(24, .medium))
                .multilineTextAlignment(.center)
                .textInputAutocapitalization(.characters)
                .autocorrectionDisabled()
                .focused($focus, equals: .code)
                .onChange(of: code) { _, new in
                    let formatted = PairingCode.format(new)
                    if formatted != new { code = formatted }
                }
                .frame(height: 64)
                .background(Palette.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .padding(.horizontal, 16)
                .padding(.top, 24)

            GroupLabel("Computer address")
            TextField("100.96.31.50:28655", text: $address)
                .font(.uiMono(16))
                .keyboardType(.URL)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .focused($focus, equals: .address)
                .padding(.horizontal, 14)
                .frame(height: 48)
                .background(Palette.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .padding(.horizontal, 16)
            Text("Shown on the computer under Settings → Remote access → Listening on.")
                .font(.ui(12.5)).foregroundStyle(Palette.faint)
                .padding(.horizontal, 22).padding(.top, 8)

            Spacer()
            Button("Continue") {
                if let parsed { submit(parsed, address.trimmingCharacters(in: .whitespaces)) }
            }
            .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 50, expand: true))
            .disabled(parsed == nil || !addressValid)
            .padding(.horizontal, 16)
            .padding(.bottom, 12)
        }
        .foregroundStyle(Palette.text)
        .background(Palette.canvas.ignoresSafeArea())
        .onAppear { focus = .code }
    }
}

/// The handshake: Noise with the computer, then its person approves.
private struct PairingStep: View {
    enum Target: Equatable {
        case offer(PairingOffer, uri: String)
        case code(PairingCode, address: String)
    }

    enum Phase: Equatable { case waiting, paired(String), failed(String) }

    var target: Target
    var done: () -> Void
    var retry: () -> Void

    @Environment(AppModel.self) private var app
    @State private var phase = Phase.waiting

    private var title: String {
        switch target {
        case let .offer(offer, _): offer.name
        case let .code(_, address): address
        }
    }

    private var hostFingerprint: String? {
        guard case let .offer(offer, _) = target else { return nil }
        return try? fingerprint(publicKey: offer.hostKey)
    }

    var body: some View {
        VStack(spacing: 0) {
            Spacer()
            ZStack {
                RoundedRectangle(cornerRadius: 28, style: .continuous)
                    .fill(Palette.panel)
                    .frame(width: 96, height: 96)
                    .overlay(RoundedRectangle(cornerRadius: 28, style: .continuous).strokeBorder(Palette.edge))
                switch phase {
                case .waiting:
                    Image(systemName: "desktopcomputer").font(.system(size: 38))
                    ProgressView().tint(Palette.running).scaleEffect(1.2).offset(x: 40, y: 40)
                case .paired:
                    Image(systemName: "checkmark").font(.system(size: 38, weight: .semibold)).foregroundStyle(Palette.success)
                case .failed:
                    Image(systemName: "exclamationmark.triangle").font(.system(size: 34)).foregroundStyle(Palette.warning)
                }
            }
            Text(headline).font(.ui(24, .bold)).multilineTextAlignment(.center).padding(.top, 22).padding(.horizontal, 24)
            Text(message)
                .font(.ui(15))
                .foregroundStyle(Palette.muted)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 30)
                .padding(.top, 8)
            if phase == .waiting, let hostFingerprint {
                Text(hostFingerprint)
                    .font(.uiMono(20, .semibold))
                    .padding(.horizontal, 18)
                    .padding(.vertical, 12)
                    .background(Palette.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .padding(.top, 20)
                Text("The computer shows the same key under Remote access.")
                    .font(.ui(12.5)).foregroundStyle(Palette.faint).padding(.top, 8)
            }
            Spacer()
            switch phase {
            case .waiting:
                Button("Cancel", action: done)
                    .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 50, expand: true))
            case .paired:
                Button("Done", action: done)
                    .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 50, expand: true))
            case .failed:
                Button("Try again", action: retry)
                    .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 50, expand: true))
            }
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 12)
        .foregroundStyle(Palette.text)
        .background(Palette.canvas.ignoresSafeArea())
        .sensoryFeedback(.success, trigger: phase)
        .task { await pair() }
    }

    private var headline: String {
        switch phase {
        case .waiting: "Approve on \(title)"
        case let .paired(name): "Paired with \(name)"
        case .failed: "Couldn’t pair"
        }
    }

    private var message: String {
        switch phase {
        case .waiting:
            if case .code = target {
                return "On the computer, check that both screens show the same key, then approve this phone."
            }
            return "The computer is asking whether to let this phone control it. Approve it there."
        case .paired:
            return "Its sessions show up in a moment. You can revoke this phone anytime from its Settings → Remote access."
        case let .failed(reason):
            return reason
        }
    }

    private func pair() async {
        guard let live = app.live else {
            phase = .failed("Pairing isn’t available in the demo. Launch without -demo or -screen.")
            return
        }
        do {
            let host: PairedHost
            switch target {
            case let .offer(_, uri): host = try await live.pair(offer: uri)
            case let .code(code, address): host = try await live.pair(code: code.description, address: address)
            }
            phase = .paired(host.name)
        } catch let error as LinkError {
            phase = .failed(HostConnection.describe(error))
        } catch {
            phase = .failed(error.localizedDescription)
        }
    }
}

// MARK: Camera

struct QRScanner: UIViewRepresentable {
    var onCode: (String) -> Void

    static var isAvailable: Bool { AVCaptureDevice.default(for: .video) != nil }

    func makeCoordinator() -> Coordinator { Coordinator(onCode: onCode) }

    func makeUIView(context: Context) -> PreviewView {
        let view = PreviewView()
        view.previewLayer.videoGravity = .resizeAspectFill
        guard let device = AVCaptureDevice.default(for: .video),
              let input = try? AVCaptureDeviceInput(device: device) else { return view }
        let session = context.coordinator.capture.session
        let output = AVCaptureMetadataOutput()
        guard session.canAddInput(input), session.canAddOutput(output) else { return view }
        session.addInput(input)
        session.addOutput(output)
        output.setMetadataObjectsDelegate(context.coordinator, queue: .main)
        output.metadataObjectTypes = [.qr]
        view.previewLayer.session = session
        context.coordinator.capture.start()
        return view
    }

    func updateUIView(_ view: PreviewView, context: Context) {
        context.coordinator.onCode = onCode
    }

    static func dismantleUIView(_ view: PreviewView, coordinator: Coordinator) {
        coordinator.capture.stop()
    }

    final class PreviewView: UIView {
        override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
        var previewLayer: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
    }

    /// `startRunning` blocks, so it runs on its own queue.
    final class Capture: @unchecked Sendable {
        let session = AVCaptureSession()
        private let queue = DispatchQueue(label: "dev.halterio.qr")
        func start() { queue.async { self.session.startRunning() } }
        func stop() { queue.async { self.session.stopRunning() } }
    }

    /// Metadata arrives on the main queue (`setMetadataObjectsDelegate(_:queue: .main)`).
    @MainActor
    final class Coordinator: NSObject, AVCaptureMetadataOutputObjectsDelegate {
        var onCode: (String) -> Void
        let capture = Capture()
        private var last: String?

        init(onCode: @escaping (String) -> Void) {
            self.onCode = onCode
        }

        nonisolated func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection) {
            guard let value = (objects.first as? AVMetadataMachineReadableCodeObject)?.stringValue else { return }
            MainActor.assumeIsolated { self.scanned(value) }
        }

        private func scanned(_ value: String) {
            guard value != last else { return }
            last = value
            onCode(value)
        }
    }
}
