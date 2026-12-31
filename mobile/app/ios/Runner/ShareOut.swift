// The app's native half of Share > FEMME: the `femme/share` channel Dart calls (FORMATS.md), and
// the background upload sessions the share extension started. iOS wakes the app, without
// Flutter's UI, when those sessions have news; the answers are read here and written into each
// share's status.json, so a share is marked sent even while FEMME is closed. After the extension
// has written a share's status once, only this process writes it.

import Flutter
import Foundation
import UIKit

enum ShareOut {
    /// One session per share, by its id: the extension's, picked up again here.
    private static var uploaders: [String: ShareUploader] = [:]
    private static let lock = NSLock()
    /// One look at the shares at a time.
    private static var looking = false
    /// How often a share's session was found held by the sheet's process since the last look
    /// from the front: the next look comes after 10 s, then every 30 s while in front.
    private static var held: [String: Int] = [:]
    /// One pending look for all held shares: each look goes over every share.
    private static var lookPending = false
    /// The look every 30 s while FEMME is in front and a share is 'sending' is planned.
    private static var ticking = false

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
        // The app came to the front: the same look as at a cold start (an app kept in memory
        // never starts again, and a sheet that heard the box's last answer itself told nobody).
        // The notification, not the app delegate: with scenes UIKit does not call
        // applicationDidBecomeActive.
        NotificationCenter.default.addObserver(
            forName: UIApplication.didBecomeActiveNotification, object: nil, queue: nil
        ) { _ in
            lock.lock()
            held.removeAll()
            lock.unlock()
            DispatchQueue.global(qos: .utility).async { resume() }
            tick()
        }
        tick()
    }

    /// While FEMME is in front and any share is 'sending': a look every 30 s, whatever keeps it
    /// there (an answer only the sheet's process heard, a session it still holds, a lost wake-up).
    /// One timer for all shares; it stops when FEMME leaves the front or nothing is 'sending', and
    /// starts again when FEMME comes to the front.
    private static func tick() {
        lock.lock()
        let already = ticking
        ticking = true
        lock.unlock()
        guard !already else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + 30) {
            // cleared here, on main, at once: a didBecomeActive right after it plans a new look
            lock.lock()
            ticking = false
            lock.unlock()
            guard UIApplication.shared.applicationState == .active else { return }
            DispatchQueue.global(qos: .utility).async {
                let sending = ShareCore.allIds().contains {
                    ShareCore.readStatus($0)?.state == "sending"
                }
                guard sending else { return }
                resume()
                tick()
            }
        }
    }

    /// iOS's `handleEventsForBackgroundURLSession`: listen to that session and tell iOS when its
    /// events are all heard.
    static func handleEvents(identifier: String, completion: @escaping () -> Void) {
        guard identifier.hasPrefix(ShareCore.sessionPrefix) else { return completion() }
        let id = String(identifier.dropFirst(ShareCore.sessionPrefix.count).prefix(26))
        uploader(id, finished: completion)
    }

    /// This process's session of a share, made once. A `finished` given goes in before the
    /// session exists, so iOS's events cannot all pass before it is there.
    @discardableResult
    private static func uploader(_ id: String, finished: (() -> Void)? = nil) -> ShareUploader {
        lock.lock()
        defer { lock.unlock() }
        // an uploader whose session ended (held by the sheet's process) is replaced
        if let up = uploaders[id], !up.isClosed {
            if let finished { up.finished = finished }
            return up
        }
        // the sheet's process still holds this share's session: this one is dead; throw it away
        // and look again after 10 s, then every 30 s while FEMME is in front (the share stays
        // 'sending'). Handed in through init: the session may end before this returns.
        let up = ShareUploader(id: id, finished: finished, dead: {
            lock.lock()
            if uploaders[id]?.isClosed == true { uploaders.removeValue(forKey: id) }
            let n = (held[id] ?? 0) + 1
            held[id] = n
            let already = lookPending
            lookPending = true
            lock.unlock()
            guard !already else { return }
            // while FEMME is in front: after 10 s, then every 30 s; one pending look for all
            DispatchQueue.main.asyncAfter(deadline: .now() + (n == 1 ? 10 : 30)) {
                lock.lock()
                lookPending = false
                lock.unlock()
                if UIApplication.shared.applicationState == .active {
                    DispatchQueue.global(qos: .utility).async { resume() }
                }
            }
        })
        uploaders[id] = up
        return up
    }

    /// At start and each time the app comes to the front: shares still 'sending' are looked at
    /// (iOS drops the transfers of an app swiped away, an extension can end before its first
    /// upload, and an answer the sheet heard itself was told to nobody): what the box lacks goes
    /// again, else the share ends. Old shares and leftovers are cleared.
    private static func resume() {
        lock.lock()
        if looking {
            lock.unlock()
            return
        }
        looking = true
        lock.unlock()
        defer {
            lock.lock()
            looking = false
            lock.unlock()
        }
        let now = Date().timeIntervalSince1970
        let ids = ShareCore.allIds()
        // how many only: no id, no name
        NSLog("femme share: looked at %ld shares", ids.count)
        for id in ids {
            guard let s = ShareCore.readStatus(id) else {
                // a folder without status.json: a sheet that ended while cutting pieces
                if let dir = ShareCore.shareDir(id), age(dir) > 3600 {
                    try? FileManager.default.removeItem(at: dir)
                }
                continue
            }
            // the sheet heard it arrive: sent, without a POST
            if s.state == "sending" || s.state == "failed", ShareCore.takeDone(id) { continue }
            let idle = now - Double(s.updated)
            // counted from `created`: no retry moves it (the box remembers an id 30 days)
            let old = now - Double(s.created) > ShareCore.keepTrying
            switch s.state {
            case "sending" where old, "failed" where old:
                expire(id)
            case "sending":
                // fills the window again; nothing in flight and nothing to send: failed
                uploader(id).pump()
            case "sent" where idle > ShareCore.keepSent:
                forget(id)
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

    /// A share not sent within a week of being made: its uploads stop, its pieces go, the row
    /// says why.
    private static func expire(_ id: String) {
        // a share that came in meanwhile stays sent
        guard let s = ShareCore.readStatus(id), s.state == "sending" || s.state == "failed" else {
            return
        }
        uploader(id).session.getAllTasks { $0.forEach { $0.cancel() } }
        for (_, url) in ShareCore.pieceFiles(id) { try? FileManager.default.removeItem(at: url) }
        ShareCore.updateStatus(id) { s in
            guard s.state == "sending" || s.state == "failed" else { return }
            s.state = "refused"
            s.error = "expired"
        }
    }

    /// Sends the pieces the box does not have yet, under the same id. `false` when nothing is left
    /// or the share is too old to go (then it is expired).
    private static func retry(_ id: String) -> Bool {
        guard let s = ShareCore.readStatus(id), s.state == "failed" || s.state == "sending",
            !ShareCore.pieceFiles(id).isEmpty
        else { return false }
        if Date().timeIntervalSince1970 - Double(s.created) > ShareCore.keepTrying {
            expire(id)
            return false
        }
        ShareCore.updateStatus(id) { s in
            s.state = "sending"
            s.error = nil
            s.tries = nil
            s.held = nil
            s.waits = nil
            s.narrow = nil
        }
        let up = uploader(id)
        up.session.getAllTasks { tasks in
            tasks.forEach { $0.cancel() }
            // nothing could be queued (no token, no box): pump ends it as failed again
            up.pump()
        }
        tick()  // the look every 30 s may have stopped: nothing was 'sending'
        return true
    }

    /// Cancels a share's uploads and removes its folder.
    private static func forget(_ id: String) {
        uploader(id).session.getAllTasks { $0.forEach { $0.cancel() } }
        lock.lock()
        uploaders.removeValue(forKey: id)?.close()
        lock.unlock()
        if let dir = ShareCore.shareDir(id) { try? FileManager.default.removeItem(at: dir) }
    }

    /// Unpaired or the box removed: every transfer is cancelled first, then targets, every share
    /// and the shared token copy go.
    private static func reset() {
        for id in ShareCore.allIds() { forget(id) }
        if let folder = ShareCore.folder() {
            try? FileManager.default.removeItem(at: folder.appendingPathComponent("targets.json"))
            try? FileManager.default.removeItem(at: folder.appendingPathComponent("last-target"))
            try? FileManager.default.removeItem(at: folder.appendingPathComponent("out"))
        }
        ShareCore.forgetSharedToken()
    }
}
