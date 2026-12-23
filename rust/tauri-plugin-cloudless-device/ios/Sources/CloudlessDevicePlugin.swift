import Network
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
    /// The blur shown over the app while it is not active.
    private var blurView: UIVisualEffectView?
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

    /// Turns the privacy screen on or off. While on, the app is covered by a
    /// blur whenever it resigns active, so the app switcher snapshot does not
    /// show the recovery key. iOS cannot block screenshots.
    @objc public func setPrivacyScreen(_ invoke: Invoke) {
        guard let args = try? invoke.parseArgs(ToggleArgs.self) else {
            return invoke.reject("Invalid privacy screen arguments")
        }
        DispatchQueue.main.async {
            self.privacyOn = args.enabled
            if args.enabled {
                if self.observers.isEmpty {
                    let center = NotificationCenter.default
                    self.observers = [
                        center.addObserver(
                            forName: UIApplication.willResignActiveNotification, object: nil,
                            queue: .main
                        ) { [weak self] _ in self?.showBlur() },
                        center.addObserver(
                            forName: UIApplication.didBecomeActiveNotification, object: nil,
                            queue: .main
                        ) { [weak self] _ in self?.hideBlur() },
                    ]
                }
            } else {
                self.observers.forEach { NotificationCenter.default.removeObserver($0) }
                self.observers = []
                self.hideBlur()
            }
            self.done(invoke)
        }
    }

    /// Covers the window with a blur (main thread, privacy screen on only).
    private func showBlur() {
        guard privacyOn, blurView == nil, let window = manager.viewController?.view.window
        else { return }
        let blur = UIVisualEffectView(effect: UIBlurEffect(style: .systemMaterial))
        blur.frame = window.bounds
        blur.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        window.addSubview(blur)
        blurView = blur
    }

    /// Removes the blur (main thread).
    private func hideBlur() {
        blurView?.removeFromSuperview()
        blurView = nil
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
