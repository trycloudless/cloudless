import Network
import QuickLook
import Tauri
import UIKit

/// `{path}`: an absolute file path, already checked on the Rust side.
struct PathArgs: Decodable {
    let path: String
}

/// `{text}`: text for the share sheet, already checked on the Rust side.
struct TextArgs: Decodable {
    let text: String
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

    /// Replies with only a problem code.
    private func problem(_ invoke: Invoke, _ code: String) {
        invoke.resolve(["problem": code])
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
            invoke.resolve()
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
                    invoke.resolve()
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
            invoke.resolve()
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
