// The app's native half of Share > FEMME: the `femme/share` channel Dart calls (FORMATS.md), and
// the background upload sessions the share extension started. iOS wakes the app, without
// Flutter's UI, when those sessions have news; the answers are read here and written into each
// share's status.json, so a share is marked sent even while FEMME is closed. After the extension
// has written a share's status once, only this process writes it.

import Flutter
import Foundation

enum ShareOut {
    /// One session per share, by its id: the extension's, picked up again here.
    private static var uploaders: [String: ShareUploader] = [:]
    private static let lock = NSLock()
    /// How long a failed share keeps its pieces for Retry.
    private static let keepFailed: TimeInterval = 7 * 24 * 3600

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
        let id = String(identifier.dropFirst(ShareCore.sessionPrefix.count).prefix(26))
        uploader(id).finished = completion
    }

    private static func uploader(_ id: String) -> ShareUploader {
        lock.lock()
        defer { lock.unlock() }
        if let up = uploaders[id] { return up }
        let up = ShareUploader(id: id)
        uploaders[id] = up
        return up
    }

    /// At start: shares still 'sending' are looked at (iOS drops the transfers of an app swiped
    /// away, and an extension can end before its first upload): with nothing in flight, what is
    /// left goes again, or the share is failed. Old shares and leftovers are cleared.
    private static func resume() {
        let now = Date().timeIntervalSince1970
        for id in ShareCore.allIds() {
            guard let s = ShareCore.readStatus(id) else {
                // a folder without status.json: a sheet that ended while cutting pieces
                if let dir = ShareCore.shareDir(id), age(dir) > 3600 {
                    try? FileManager.default.removeItem(at: dir)
                }
                continue
            }
            let idle = now - Double(s.updated)
            switch s.state {
            case "sending":
                let up = uploader(id)
                up.hasTasks { busy in
                    guard !busy else { return }
                    if !up.sendAll() {
                        ShareCore.updateStatus(id) { s in
                            if s.state == "sending" {
                                s.state = "failed"
                                s.error = "not sent"
                            }
                        }
                    }
                }
            case "sent" where idle > ShareCore.keepSent:
                forget(id)
            case "failed" where idle > keepFailed:
                expire(id)
            case "refused" where idle > ShareCore.keepSent:
                forget(id)
            default:
                break
            }
        }
        if let out = ShareCore.outbox(),
            let names = try? FileManager.default.contentsOfDirectory(atPath: out.path)
        {
            for n in names where n.hasPrefix(".stage-") {
                let url = out.appendingPathComponent(n)
                if age(url) > 3600 { try? FileManager.default.removeItem(at: url) }
            }
        }
    }

    private static func age(_ url: URL) -> TimeInterval {
        let made = (try? url.resourceValues(forKeys: [.creationDateKey]).creationDate) ?? .distantPast
        return Date().timeIntervalSince(made)
    }

    /// A failed share nobody retried for a week: its pieces go, the row says why.
    private static func expire(_ id: String) {
        for (_, url) in ShareCore.pieceFiles(id) { try? FileManager.default.removeItem(at: url) }
        ShareCore.updateStatus(id) { s in
            s.state = "refused"
            s.error = "expired"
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
        let up = uploader(id)
        up.session.getAllTasks { tasks in
            tasks.forEach { $0.cancel() }
            up.sendAll()
        }
        return true
    }

    /// Cancels a share's uploads and removes its folder.
    private static func forget(_ id: String) {
        uploader(id).session.getAllTasks { $0.forEach { $0.cancel() } }
        lock.lock()
        uploaders.removeValue(forKey: id)?.session.invalidateAndCancel()
        lock.unlock()
        if let dir = ShareCore.shareDir(id) { try? FileManager.default.removeItem(at: dir) }
    }

    /// Unpaired or the box removed: every transfer is cancelled first, then targets, every share
    /// and the shared token copy go.
    private static func reset() {
        for id in ShareCore.allIds() { forget(id) }
        if let folder = ShareCore.folder() {
            try? FileManager.default.removeItem(at: folder.appendingPathComponent("targets.json"))
            try? FileManager.default.removeItem(at: folder.appendingPathComponent("out"))
        }
        ShareCore.forgetSharedToken()
    }
}
