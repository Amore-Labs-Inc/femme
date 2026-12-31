// The app's native half of Share > FEMME: the `femme/share` channel Dart calls (FORMATS.md), and
// the background upload sessions the share extension started. iOS wakes the app, without
// Flutter's UI, when those sessions have news; the answers are read here and written into each
// share's status.json, so a share is marked sent even while FEMME is closed.

import Flutter
import Foundation

enum ShareOut {
    /// Sessions this process listens to, by identifier.
    private static var uploaders: [String: ShareUploader] = [:]
    private static let lock = NSLock()

    static func register(with messenger: FlutterBinaryMessenger) {
        let channel = FlutterMethodChannel(name: "femme/share", binaryMessenger: messenger)
        channel.setMethodCallHandler { call, result in
            let args = call.arguments as? [String: Any]
            switch call.method {
            case "folder":
                result(ShareCore.folder()?.path)
            case "retry":
                result((args?["id"] as? String).map(retry) ?? false)
            case "forget":
                if let id = args?["id"] as? String { forget(id) }
                result(nil)
            case "reset":
                reset()
                result(nil)
            default:
                result(FlutterMethodNotImplemented)
            }
        }
        DispatchQueue.global(qos: .utility).async { resume() }
    }

    /// iOS's `handleEventsForBackgroundURLSession`: listen to that session and tell iOS when its
    /// events are all heard.
    static func handleEvents(identifier: String, completion: @escaping () -> Void) {
        guard identifier.hasPrefix(ShareCore.sessionPrefix) else { return completion() }
        let up = uploader(identifier)
        up.finished = completion
    }

    private static func uploader(_ identifier: String) -> ShareUploader {
        lock.lock()
        defer { lock.unlock() }
        if let up = uploaders[identifier] { return up }
        // `<prefix><id>` or `<prefix><id>.r<n>` (a retry's own session)
        let rest = identifier.dropFirst(ShareCore.sessionPrefix.count)
        let id = String(rest.prefix(26))
        let up = ShareUploader(id: id, identifier: identifier)
        uploaders[identifier] = up
        return up
    }

    /// At start: listen to the sessions of shares still sending, and tidy the outbox.
    private static func resume() {
        let now = Date().timeIntervalSince1970
        for id in ShareCore.allIds() {
            guard let s = ShareCore.readStatus(id) else { continue }
            switch s.state {
            case "sending":
                _ = uploader(ShareCore.sessionPrefix + id)
            case "sent" where now - Double(s.updated) > ShareCore.keepSent:
                forget(id)
            case "preparing" where now - Double(s.updated) > 3600:
                forget(id)
            default:
                break
            }
        }
        // what a sheet closed mid-way left
        if let out = ShareCore.outbox(),
            let names = try? FileManager.default.contentsOfDirectory(atPath: out.path)
        {
            for n in names where n.hasPrefix(".stage-") {
                let url = out.appendingPathComponent(n)
                let made = (try? url.resourceValues(forKeys: [.creationDateKey]).creationDate) ?? .distantPast
                if Date().timeIntervalSince(made) > 3600 { try? FileManager.default.removeItem(at: url) }
            }
        }
    }

    /// Sends the pieces the box does not have yet, under the same id. `false` when nothing is left.
    private static func retry(_ id: String) -> Bool {
        guard let s = ShareCore.readStatus(id), s.state == "failed" || s.state == "sending",
            !ShareCore.pieceFiles(id).isEmpty
        else { return false }
        ShareCore.updateStatus(id) { s in
            s.state = "sending"
            s.error = nil
            s.tries = nil
        }
        let identifier = ShareCore.sessionPrefix + id + ".r\(Int(Date().timeIntervalSince1970))"
        return uploader(identifier).sendAll()
    }

    /// Cancels a share's uploads and removes its folder.
    private static func forget(_ id: String) {
        lock.lock()
        let mine = uploaders.filter { $0.key.hasPrefix(ShareCore.sessionPrefix + id) }
        lock.unlock()
        for (_, up) in mine { up.session.invalidateAndCancel() }
        if let dir = ShareCore.shareDir(id) { try? FileManager.default.removeItem(at: dir) }
    }

    /// Unpaired or the box removed: targets, every share and the shared token copy go.
    private static func reset() {
        for id in ShareCore.allIds() { forget(id) }
        if let folder = ShareCore.folder() {
            try? FileManager.default.removeItem(at: folder.appendingPathComponent("targets.json"))
            try? FileManager.default.removeItem(at: folder.appendingPathComponent("out"))
        }
        ShareCore.forgetSharedToken()
    }
}
