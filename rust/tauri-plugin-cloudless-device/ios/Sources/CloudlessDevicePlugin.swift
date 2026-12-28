import Network
import os
import QuickLook
import Tauri
import UIKit
import UniformTypeIdentifiers

/// `{path}`: an absolute file path, already checked on the Rust side.
struct PathArgs: Decodable {
    let path: String
}

/// `{text}`: text for the share sheet, already checked on the Rust side.
struct TextArgs: Decodable {
    let text: String
}

/// `{enabled}` for the privacy screen and keep-awake.
struct ToggleArgs: Decodable {
    let enabled: Bool
}

/// `{text, expirySecs, label}` for a sensitive copy.
struct ClipArgs: Decodable {
    let text: String
    let expirySecs: Double
    let label: String
}

/// Feeds one file to Quick Look. Kept alive by the preview controller.
class PreviewSource: NSObject, QLPreviewControllerDataSource {
    let url: URL

    init(url: URL) {
        self.url = url
    }

    func numberOfPreviewItems(in controller: QLPreviewController) -> Int {
        return 1
    }

    func previewController(_ controller: QLPreviewController, previewItemAt index: Int)
        -> QLPreviewItem
    {
        return url as NSURL
    }
}

/// Phone features CloudLess needs from iOS, kept thin: each command calls
/// the OS and replies `{}` or `{problem: "<code>"}` (see the Rust
/// `ActionProblem`). Path checks and messages live in Rust.
@available(iOS 14.0, *)
class CloudlessDevicePlugin: Plugin {

    /// Whether the privacy screen is on (main thread only).
    private var privacyOn = false
    /// The opaque cover shown over the app while it is not active.
    private var coverView: UIView?
    /// Logs when the privacy screen and its cover turn on or off, so it can
    /// be checked in Console. Never logs the key or any other content.
    private let privacyLog = Logger(subsystem: "app.cloudless.device", category: "privacy")
    /// Observers for the app becoming inactive / active again.
    private var observers: [NSObjectProtocol] = []
    /// The pasteboard change count right after the app's own copy.
    private var copiedChangeCount: Int?

    /// Replies with only a problem code.
    private func problem(_ invoke: Invoke, _ code: String) {
        invoke.resolve(["problem": code])
    }

    /// Replies `{}`: the command went ahead. A bare `invoke.resolve()` sends
    /// `null`, which the Rust side used to reject as "invalid type: null,
    /// expected struct ActionReply" and so reported an error for an action
    /// that worked. Every command replies through this or `problem`.
    private func done(_ invoke: Invoke) {
        let empty: JsonObject = [:]
        invoke.resolve(empty)
    }

    /// Opens the file in Quick Look.
    @objc public func openFile(_ invoke: Invoke) {
        guard let args = try? invoke.parseArgs(PathArgs.self) else {
            return problem(invoke, "failed")
        }
        let url = URL(fileURLWithPath: args.path)
        DispatchQueue.main.async {
            guard let vc = self.manager.viewController else {
                return self.problem(invoke, "no_screen")
            }
            let preview = QLPreviewController()
            let source = PreviewSource(url: url)
            // The data source is weak; keep it alive with the controller.
            objc_setAssociatedObject(preview, "source", source, .OBJC_ASSOCIATION_RETAIN)
            preview.dataSource = source
            vc.present(preview, animated: true, completion: nil)
            self.done(invoke)
        }
    }

    /// Opens the share sheet for a file.
    @objc public func shareFile(_ invoke: Invoke) {
        guard let args = try? invoke.parseArgs(PathArgs.self) else {
            return problem(invoke, "failed")
        }
        present(invoke, items: [URL(fileURLWithPath: args.path)])
    }

    /// Opens the share sheet for plain text ("Save to Files / share" for the
    /// recovery key). Nothing is written to disk.
    @objc public func shareText(_ invoke: Invoke) {
        guard let args = try? invoke.parseArgs(TextArgs.self) else {
            return problem(invoke, "failed")
        }
        present(invoke, items: [args.text])
    }

    /// Opens a folder in the Files app ("Open in Files").
    @objc public func showFolder(_ invoke: Invoke) {
        guard let args = try? invoke.parseArgs(PathArgs.self) else {
            return problem(invoke, "failed")
        }
        var parts = URLComponents()
        parts.scheme = "shareddocuments"
        parts.path = args.path
        guard let url = parts.url else {
            return problem(invoke, "failed")
        }
        DispatchQueue.main.async {
            UIApplication.shared.open(url, options: [:]) { opened in
                if opened {
                    self.done(invoke)
                } else {
                    self.problem(invoke, "no_app")
                }
            }
        }
    }

    /// The current network, read once: `{type: "wifi" | "cellular" | "other" | "none"}`.
    /// The monitor is cancelled after its first answer, or after two seconds
    /// with "other" (no warning), so nothing keeps running.
    @objc public func networkType(_ invoke: Invoke) {
        let monitor = NWPathMonitor()
        let queue = DispatchQueue(label: "app.cloudless.network-type")
        var answered = false
        // Runs on `queue` only, so `answered` needs no lock.
        let answer: (String) -> Void = { kind in
            if answered { return }
            answered = true
            monitor.cancel()
            invoke.resolve(["type": kind])
        }
        monitor.pathUpdateHandler = { path in
            if path.status != .satisfied {
                answer("none")
            } else if path.usesInterfaceType(.wifi) {
                answer("wifi")
            } else if path.usesInterfaceType(.cellular) {
                answer("cellular")
            } else {
                answer("other")
            }
        }
        monitor.start(queue: queue)
        queue.asyncAfter(deadline: .now() + 2) { answer("other") }
    }

    /// `{model, osVersion}`: "iPhone" or "iPad" from the interface idiom, and
    /// "iOS <version>". Nothing that identifies this phone.
    @objc public func deviceInfo(_ invoke: Invoke) {
        DispatchQueue.main.async {
            let device = UIDevice.current
            let model = device.userInterfaceIdiom == .pad ? "iPad" : "iPhone"
            invoke.resolve(["model": model, "osVersion": "iOS " + device.systemVersion])
        }
    }

    /// Turns the privacy screen on or off. While on, the app is covered by an
    /// opaque view whenever it resigns active or enters the background, so
    /// the app switcher snapshot does not show the recovery key. The cover is
    /// solid (not a blur) so nothing is readable even mid-transition. iOS
    /// cannot block screenshots.
    @objc public func setPrivacyScreen(_ invoke: Invoke) {
        guard let args = try? invoke.parseArgs(ToggleArgs.self) else {
            return invoke.reject("Invalid privacy screen arguments")
        }
        DispatchQueue.main.async {
            self.privacyOn = args.enabled
            self.privacyLog.info("privacy screen \(args.enabled ? "on" : "off", privacy: .public)")
            if args.enabled {
                if self.observers.isEmpty {
                    let center = NotificationCenter.default
                    // Both: willResignActive comes first (switcher, Control
                    // Centre); didEnterBackground is the last chance before
                    // the snapshot if the first was missed.
                    let cover: (Notification) -> Void = { [weak self] _ in self?.showCover() }
                    self.observers = [
                        center.addObserver(
                            forName: UIApplication.willResignActiveNotification, object: nil,
                            queue: .main, using: cover),
                        center.addObserver(
                            forName: UIApplication.didEnterBackgroundNotification, object: nil,
                            queue: .main, using: cover),
                        center.addObserver(
                            forName: UIApplication.didBecomeActiveNotification, object: nil,
                            queue: .main
                        ) { [weak self] _ in self?.hideCover() },
                    ]
                }
            } else {
                self.observers.forEach { NotificationCenter.default.removeObserver($0) }
                self.observers = []
                self.hideCover()
            }
            self.done(invoke)
        }
    }

    /// The window to cover: the web view's own window, else the key window
    /// of the active scene (the web view's window can be nil while a sheet
    /// or another controller is presented).
    private func coverWindow() -> UIWindow? {
        if let window = manager.viewController?.view.window {
            return window
        }
        let windows = UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .flatMap { $0.windows }
        return windows.first(where: { $0.isKeyWindow }) ?? windows.first
    }

    /// Covers the window with an opaque view above everything else (main
    /// thread, privacy screen on only).
    private func showCover() {
        guard privacyOn, coverView == nil else { return }
        guard let window = coverWindow() else {
            privacyLog.error("privacy cover: no window to cover")
            return
        }
        let cover = UIView(frame: window.bounds)
        cover.backgroundColor = UIColor.systemBackground
        cover.isOpaque = true
        cover.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        window.addSubview(cover)
        window.bringSubviewToFront(cover)
        coverView = cover
        privacyLog.info("privacy cover shown")
    }

    /// Removes the cover (main thread).
    private func hideCover() {
        guard let cover = coverView else { return }
        cover.removeFromSuperview()
        coverView = nil
        privacyLog.info("privacy cover removed")
    }

    /// Keeps the screen on while a backup runs (the idle timer is off only
    /// while this app is in front; iOS restores it when the app leaves).
    @objc public func setKeepAwake(_ invoke: Invoke) {
        guard let args = try? invoke.parseArgs(ToggleArgs.self) else {
            return invoke.reject("Invalid keep-awake arguments")
        }
        DispatchQueue.main.async {
            UIApplication.shared.isIdleTimerDisabled = args.enabled
            self.done(invoke)
        }
    }

    /// Copies text local-only (not to other devices through Universal
    /// Clipboard) with an expiry, so iOS removes it after `expirySecs`.
    @objc public func copySensitive(_ invoke: Invoke) {
        guard let args = try? invoke.parseArgs(ClipArgs.self) else {
            return invoke.reject("Invalid copy arguments")
        }
        DispatchQueue.main.async {
            let board = UIPasteboard.general
            board.setItems(
                [[UTType.utf8PlainText.identifier: args.text]],
                options: [
                    .localOnly: true,
                    .expirationDate: Date().addingTimeInterval(args.expirySecs),
                ])
            self.copiedChangeCount = board.changeCount
            self.done(invoke)
        }
    }

    /// Clears the pasteboard only if nothing was copied since the app's own
    /// copy. Replies `{cleared}`.
    @objc public func clearSensitiveClipboard(_ invoke: Invoke) {
        DispatchQueue.main.async {
            let board = UIPasteboard.general
            var cleared = false
            if let count = self.copiedChangeCount, board.changeCount == count {
                board.items = []
                cleared = true
            }
            self.copiedChangeCount = nil
            invoke.resolve(["cleared": cleared])
        }
    }

    /// Shows a share sheet; on iPad it is anchored to the screen centre.
    private func present(_ invoke: Invoke, items: [Any]) {
        DispatchQueue.main.async {
            guard let vc = self.manager.viewController else {
                return self.problem(invoke, "no_screen")
            }
            let sheet = UIActivityViewController(activityItems: items, applicationActivities: nil)
            if let popover = sheet.popoverPresentationController {
                popover.sourceView = vc.view
                popover.sourceRect = CGRect(
                    x: vc.view.bounds.midX, y: vc.view.bounds.midY, width: 0, height: 0)
                popover.permittedArrowDirections = []
            }
            vc.present(sheet, animated: true, completion: nil)
            self.done(invoke)
        }
    }
}

@_cdecl("init_plugin_cloudless_device")
func initPlugin() -> Plugin {
    if #available(iOS 14.0, *) {
        return CloudlessDevicePlugin()
    } else {
        fatalError("CloudlessDevicePlugin requires iOS 14.0 or later")
    }
}
