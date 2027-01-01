// What the share extension and the app's native part both use: the App Group folder, the formats
// of FORMATS.md, the device token, cutting a share into pieces, and the background upload that
// carries them to the box's POST /api/share. Compiled into both targets.
//
// No line logged here names a chat, a file or the words.

import Foundation
import Security

enum ShareCore {
    static let group = "group.org.exposureai.femme"
    /// Most bytes in one piece (the box's PIECE_MAX).
    static let pieceMax = 16 << 20
    /// Most files in one share, and most bytes (the box's FILES_MAX and BYTES_MAX).
    static let filesMax = 16
    static let bytesMax: Int64 = 1 << 30
    /// How long iOS may take to send one piece before it counts as failed. After that only Retry
    /// sends it again.
    static let pieceTimeout: TimeInterval = 20 * 3600
    /// How long a sent share's status is kept.
    static let keepSent: TimeInterval = 7 * 24 * 3600
    /// How long after it was made a share may still go up (Retry, or the app's look at the
    /// 'sending' ones); then its pieces go and it is 'expired' ("too old, share it again").
    /// Counted from `created`, which no retry moves, and well under the 30 days the box remembers
    /// a delivered id: a share can never reach the chat twice.
    static let keepTrying: TimeInterval = 14 * 24 * 3600
    /// What one share has in flight at once, each piece counted as the box counts it (whole MiB
    /// rounded up, at least 1: a 16 MiB piece with its description is 17): about half of the 64
    /// the whole box receives at once, so two pieces of a video go side by side. A share of photos goes in one go, also
    /// with the app closed; a big video 32 MB at a time (iOS wakes the app for the next when all
    /// in flight have ended). More at once would share the line, each with the box's 5 minutes
    /// for a body.
    static let windowBytes: Int64 = 34 << 20
    /// Connections to the box per share.
    static let connections = 4
    /// The background sessions' identifiers start with this; the rest is the share's id.
    static let sessionPrefix = "org.exposureai.femmeMobile.share."

    /// `<group>/share/`, made when missing, protected until first unlock and kept out of backups.
    static func folder() -> URL? {
        guard
            let root = FileManager.default.containerURL(
                forSecurityApplicationGroupIdentifier: group)
        else { return nil }
        var dir = root.appendingPathComponent("share", isDirectory: true)
        let fm = FileManager.default
        if !fm.fileExists(atPath: dir.path) {
            try? fm.createDirectory(
                at: dir, withIntermediateDirectories: true,
                attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication])
        }
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? dir.setResourceValues(values)
        return dir
    }

    static func outbox() -> URL? {
        guard let dir = folder()?.appendingPathComponent("out", isDirectory: true) else { return nil }
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    static func shareDir(_ id: String) -> URL? {
        outbox()?.appendingPathComponent(id, isDirectory: true)
    }

    /// Writes `data` whole: to `<name>.tmp`, then renamed over `url`.
    static func writeWhole(_ data: Data, to url: URL) throws {
        let tmp = url.appendingPathExtension("tmp")
        try data.write(to: tmp, options: [.completeFileProtectionUntilFirstUserAuthentication])
        if FileManager.default.fileExists(atPath: url.path) {
            _ = try FileManager.default.replaceItemAt(url, withItemAt: tmp)
        } else {
            try FileManager.default.moveItem(at: tmp, to: url)
        }
    }

    // MARK: targets.json (the app's Dart writes it)

    struct Target: Codable, Equatable {
        let sid: String
        let name: String
        let kind: String
        /// Not in the list, only found by searching: archived, or older than those listed.
        var more: Bool? = nil
    }

    struct Targets: Codable {
        let v: Int
        let base: String
        let targets: [Target]
    }

    static func targets() -> Targets? {
        guard let url = folder()?.appendingPathComponent("targets.json"),
            let data = try? Data(contentsOf: url),
            let t = try? JSONDecoder().decode(Targets.self, from: data), t.v == 1,
            !t.targets.isEmpty, URL(string: t.base) != nil
        else { return nil }
        return t
    }

    // MARK: status.json (only Swift writes it)

    struct Status: Codable {
        var v = 1
        let id: String
        let created: Int
        var updated: Int
        let sid: String
        let target: String
        let base: String
        let files: Int
        let bytes: Int64
        let pieces: Int
        var have: Int
        var state: String
        var error: String?
        /// Tries per piece number, so a piece the box keeps refusing ends as failed.
        var tries: [String: Int]?
        /// Pieces the box has (from its answers' `missing`); their files stay until `done`.
        var acked: [Int]?
        /// Pieces given up in this round (no connection, too many tries): Retry sends them again.
        var held: [Int]?
        /// 429s per piece number: the box was busy; they wait longer each time and are not tries.
        var waits: [String: Int]?
        /// A piece was cut off (no answer, 408, 502): from then on one piece at a time.
        var narrow: Bool?
        /// When a cut last counted as a try (unix seconds).
        var lastCut: Int?
    }

    private static let statusLock = NSLock()

    static func readStatus(_ id: String) -> Status? {
        guard let url = shareDir(id)?.appendingPathComponent("status.json"),
            let data = try? Data(contentsOf: url),
            let s = try? JSONDecoder().decode(Status.self, from: data), s.v == 1
        else { return nil }
        return s
    }

    /// Reads, changes and writes a share's status under one lock (one process writes at a time:
    /// the extension while its sheet is up, the app after).
    @discardableResult
    static func updateStatus(_ id: String, _ change: (inout Status) -> Void) -> Status? {
        statusLock.lock()
        defer { statusLock.unlock() }
        guard var s = readStatus(id), let dir = shareDir(id) else { return nil }
        change(&s)
        s.updated = Int(Date().timeIntervalSince1970)
        if let data = try? JSONEncoder().encode(s) {
            try? writeWhole(data, to: dir.appendingPathComponent("status.json"))
        }
        return s
    }

    static func writeStatus(_ s: Status) throws {
        guard let dir = shareDir(s.id) else { throw CocoaError(.fileNoSuchFile) }
        try writeWhole(JSONEncoder().encode(s), to: dir.appendingPathComponent("status.json"))
    }

    static func allIds() -> [String] {
        guard let out = outbox(),
            let names = try? FileManager.default.contentsOfDirectory(atPath: out.path)
        else { return [] }
        return names.filter { $0.count == 26 }
    }

    // MARK: the token

    /// The device token the app keeps with flutter_secure_storage (service, account and group as
    /// in FORMATS.md), or the shared copy when the app's own item cannot be read from here.
    static func token() -> String? {
        let own: [(String, String, String?)] = [
            ("flutter_secure_storage_service", "femme.token", appGroupPrefix() + "org.exposureai.femmeMobile"),
            ("flutter_secure_storage_service", "femme.token", nil),
            ("femme.share", "token", appGroupPrefix() + "org.exposureai.femme.shared"),
        ]
        for (service, account, group) in own {
            var q: [CFString: Any] = [
                kSecClass: kSecClassGenericPassword,
                kSecAttrService: service,
                kSecAttrAccount: account,
                kSecReturnData: true,
                kSecMatchLimit: kSecMatchLimitOne,
            ]
            if let group { q[kSecAttrAccessGroup] = group }
            var out: AnyObject?
            if SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess,
                let data = out as? Data, let t = String(data: data, encoding: .utf8), !t.isEmpty
            {
                return t
            }
        }
        return nil
    }

    /// The team's prefix of keychain access groups.
    static func appGroupPrefix() -> String { "RYTWUZ23JG." }

    static func forgetSharedToken() {
        let q: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: "femme.share",
            kSecAttrAccount: "token",
            kSecAttrAccessGroup: appGroupPrefix() + "org.exposureai.femme.shared",
        ]
        SecItemDelete(q as CFDictionary)
    }

    // MARK: ids

    /// A new ULID: 48 bits of milliseconds, 80 random, Crockford's base 32 (26 characters, the
    /// first carrying the top 3 of 128 bits).
    static func ulid() -> String {
        let alphabet = Array("0123456789ABCDEFGHJKMNPQRSTVWXYZ")
        var bytes = [UInt8](repeating: 0, count: 16)
        let ms = UInt64(Date().timeIntervalSince1970 * 1000)
        for i in 0..<6 { bytes[i] = UInt8((ms >> (8 * UInt64(5 - i))) & 0xff) }
        _ = bytes.withUnsafeMutableBufferPointer { buf in
            SecRandomCopyBytes(kSecRandomDefault, 10, buf.baseAddress! + 6)
        }
        // bit b of the 130-bit string (2 zero bits, then the 128), most significant first
        func bit(_ b: Int) -> Int {
            let i = b - 2
            if i < 0 { return 0 }
            return Int((bytes[i / 8] >> (7 - UInt8(i % 8))) & 1)
        }
        var out = ""
        for c in 0..<26 {
            var v = 0
            for b in 0..<5 { v = (v << 1) | bit(c * 5 + b) }
            out.append(alphabet[v])
        }
        return out
    }

    // MARK: pieces

    struct FileIn {
        let url: URL
        let name: String
        let size: Int64
    }

    /// Cuts a share into piece files `p-<k>` in its folder: each is a request body (u32 length,
    /// JSON, bytes). Reads at most one piece into memory at a time.
    static func writePieces(
        id: String, sid: String, text: String, files: [FileIn], into dir: URL
    ) throws -> Int {
        var cuts: [(file: Int, at: Int64, len: Int)] = []
        for (n, f) in files.enumerated() {
            if f.size == 0 { cuts.append((n, 0, 0)) }
            var at: Int64 = 0
            while at < f.size {
                let len = Int(min(Int64(pieceMax), f.size - at))
                cuts.append((n, at, len))
                at += Int64(len)
            }
        }
        let list = files.map { ["name": $0.name, "size": $0.size] as [String: Any] }
        func meta(_ piece: [String: Any]?) throws -> Data {
            var m: [String: Any] = [
                "v": 2, "id": id, "sid": sid, "text": text, "files": list, "pieces": cuts.count,
            ]
            if let piece { m["piece"] = piece }
            return try JSONSerialization.data(withJSONObject: m)
        }
        func frame(_ json: Data) -> Data {
            var n = UInt32(json.count).bigEndian
            var d = Data(bytes: &n, count: 4)
            d.append(json)
            return d
        }
        if cuts.isEmpty {
            try writeWhole(frame(try meta(nil)), to: dir.appendingPathComponent("p-0"))
            return 1
        }
        var handles: [Int: FileHandle] = [:]
        defer { handles.values.forEach { try? $0.close() } }
        for (k, c) in cuts.enumerated() {
            // Copied from the file in steps of `step`, each in its own pool: never a whole piece
            // in memory (the extension is killed at about 120 MB).
            let url = dir.appendingPathComponent("p-\(k)")
            let tmp = url.appendingPathExtension("tmp")
            let head = frame(try meta(["k": k, "file": c.file, "at": c.at]))
            guard
                FileManager.default.createFile(
                    atPath: tmp.path, contents: head,
                    attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication])
            else { throw CocoaError(.fileWriteUnknown) }
            let out = try FileHandle(forWritingTo: tmp)
            do {
                _ = try out.seekToEnd()
                if c.len > 0 {
                    let h = try handles[c.file] ?? FileHandle(forReadingFrom: files[c.file].url)
                    handles[c.file] = h
                    try h.seek(toOffset: UInt64(c.at))
                    var left = c.len
                    while left > 0 {
                        try autoreleasepool {
                            guard let bytes = try h.read(upToCount: min(step, left)), !bytes.isEmpty
                            else { throw CocoaError(.fileReadCorruptFile) }
                            try out.write(contentsOf: bytes)
                            left -= bytes.count
                        }
                    }
                }
                try out.synchronize()
                try out.close()
            } catch {
                try? out.close()
                try? FileManager.default.removeItem(at: tmp)
                throw error
            }
            try? FileManager.default.removeItem(at: url)
            try FileManager.default.moveItem(at: tmp, to: url)
        }
        return cuts.count
    }

    /// The bytes one step of cutting reads and writes.
    static let step = 1 << 20

    /// The chat shared to last: `<group>/share/last-target`, the sheet its one writer.
    static func lastTarget() -> String? {
        guard let url = folder()?.appendingPathComponent("last-target"),
            let s = try? String(contentsOf: url, encoding: .utf8)
        else { return nil }
        let sid = s.trimmingCharacters(in: .whitespacesAndNewlines)
        return sid.isEmpty ? nil : sid
    }

    static func setLastTarget(_ sid: String) {
        guard let url = folder()?.appendingPathComponent("last-target") else { return }
        try? writeWhole(Data(sid.utf8), to: url)
    }

    /// The sheet's own mark that it heard the box say `done` (its one writer is the sheet).
    static func doneMark(_ id: String) -> URL? {
        shareDir(id)?.appendingPathComponent("done")
    }

    /// The app's side: a share the sheet heard arrive is `sent`, its pieces go. `true` when so.
    @discardableResult
    static func takeDone(_ id: String) -> Bool {
        guard let mark = doneMark(id), FileManager.default.fileExists(atPath: mark.path) else {
            return false
        }
        updateStatus(id) { s in
            guard s.state == "sending" || s.state == "failed" else { return }
            s.state = "sent"
            s.have = s.pieces
            s.error = nil
            s.narrow = nil
        }
        for (_, url) in pieceFiles(id) { try? FileManager.default.removeItem(at: url) }
        return true
    }

    /// The piece files still in a share's folder, by number.
    static func pieceFiles(_ id: String) -> [Int: URL] {
        guard let dir = shareDir(id),
            let names = try? FileManager.default.contentsOfDirectory(atPath: dir.path)
        else { return [:] }
        var out: [Int: URL] = [:]
        for n in names where n.hasPrefix("p-") && !n.hasSuffix(".tmp") {
            if let k = Int(n.dropFirst(2)) { out[k] = dir.appendingPathComponent(n) }
        }
        return out
    }
}

/// The background upload of a share's pieces, and what the box answers. The extension starts it;
/// iOS carries it on after the sheet closes and wakes the app (not the extension) with its ends,
/// where the app's native part makes a `ShareUploader` with the same identifier to hear them.
///
/// At most `ShareCore.windowBytes` are in flight (one piece after a cut); each answer the app
/// hears puts the next ones up (iOS may hold back pieces queued while the app is in the background
/// until it sees fit).
/// A piece's file stays until the box says `done`, so whatever the box lost can go again. When
/// nothing is in flight and nothing is left to send without `done`, the share is `failed`.
final class ShareUploader: NSObject, URLSessionDataDelegate {
    let id: String
    /// Whether this process writes the share's status: the app's native part does; the extension
    /// writes status.json once, before the first upload, and never again (FORMATS.md).
    let writes: Bool
    private(set) var session: URLSession!
    private var answers: [Int: Data] = [:]
    /// Pieces this process queued whose answers it has not heard yet.
    private var queued: Set<Int> = []
    /// When this process made each of its tasks: a cut task that lived under 2 s died at once.
    private var started: [Int: Date] = [:]
    /// What the sheet's process heard the box has, without writing it: so the sheet can put up
    /// the next pieces itself while it lives (iOS wakes the app only for what it hears).
    private var heardHere: Set<Int> = []
    private var overHere = false
    /// A piece was cut off while the sheet's process heard it (which writes no 'narrow').
    private var narrowHere = false
    /// Set before the session is invalidated: a task made after that would be a crash.
    private var closed = false
    /// 'dead' was called already (once per uploader).
    private var deadTold = false
    /// Called when iOS ends this process's session because another process holds the same
    /// identifier (-996, the sheet's process still alive): the app throws this uploader away and
    /// looks again a little later.
    var dead: (() -> Void)?
    private let lock = NSLock()
    /// One pump at a time, so two answers at once do not both fill the same room.
    private let pumpLock = NSLock()
    /// Called once iOS has handed over every event of this session (the app's wake-up).
    var finished: (() -> Void)?

    /// `finished` and `dead` are set before the session exists: its events, and its end, may all
    /// come before this returns.
    init(
        id: String, writes: Bool = true, finished: (() -> Void)? = nil,
        dead: (() -> Void)? = nil
    ) {
        self.id = id
        self.writes = writes
        self.finished = finished
        self.dead = dead
        super.init()
        let config = URLSessionConfiguration.background(
            withIdentifier: ShareCore.sessionPrefix + id)
        config.sharedContainerIdentifier = ShareCore.group
        config.sessionSendsLaunchEvents = true
        config.isDiscretionary = false
        config.httpMaximumConnectionsPerHost = ShareCore.connections
        config.timeoutIntervalForResource = ShareCore.pieceTimeout
        session = URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }

    /// The piece numbers iOS still carries for this share.
    func inFlight(_ answer: @escaping (Set<Int>) -> Void) {
        session.getAllTasks { tasks in
            let live = tasks.filter { $0.state == .running || $0.state == .suspended }
            answer(Set(live.compactMap { $0.taskDescription.flatMap(Int.init) }))
        }
    }

    /// Fills the window with pieces the box does not have and this round has not given up. With
    /// nothing in flight and nothing to queue, the app's side ends the share as `failed`.
    /// `done(true)` when something is in flight afterwards.
    func pump(after delay: TimeInterval = 0, _ done: ((Bool) -> Void)? = nil) {
        inFlight { carried in
            self.pumpLock.lock()
            defer { self.pumpLock.unlock() }
            // an ended session decides nothing: the share stays as it is for the next look
            self.lock.lock()
            let ended = self.closed
            self.lock.unlock()
            if ended {
                done?(false)
                return
            }
            // the sheet heard it arrive: sent, no upload
            if self.writes, ShareCore.takeDone(self.id) {
                self.session.getAllTasks { $0.forEach { $0.cancel() } }
                done?(false)
                return
            }
            guard let s = ShareCore.readStatus(self.id), s.state == "sending" else {
                done?(false)
                return
            }
            // paired with another box since: this token is not for the old one's address
            if let now = ShareCore.targets()?.base, now != s.base {
                if self.writes {
                    ShareCore.updateStatus(self.id) { s in
                        if s.state == "sending" { s.state = "refused"; s.error = "not paired" }
                    }
                }
                done?(false)
                return
            }
            self.lock.lock()
            let busy = carried.union(self.queued)
            let heard = self.heardHere
            let over = self.overHere
            let narrowed = self.narrowHere
            self.lock.unlock()
            if over {
                if !self.writes { self.letGo() }
                done?(!busy.isEmpty)
                return
            }
            let skip = busy.union(s.acked ?? []).union(s.held ?? []).union(heard)
            let left = ShareCore.pieceFiles(self.id).filter { !skip.contains($0.key) }
                .sorted { $0.key < $1.key }
            // what is in flight, in bytes (pieces queued by another process count as whole)
            let files = ShareCore.pieceFiles(self.id)
            func size(_ url: URL?) -> Int64 {
                guard let url, let s = try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize
                else { return Int64(ShareCore.pieceMax) }
                // as the box counts it: whole MiB, rounded up, at least 1
                let mib = Int64(1 << 20)
                return max(1, (Int64(s) + mib - 1) / mib) * mib
            }
            var bytes = busy.reduce(Int64(0)) { $0 + size(files[$1]) }
            var count = busy.count
            // after a cut piece, one piece at a time
            let narrow = (s.narrow ?? false) || narrowed
            var put = 0
            for (k, file) in left {
                let n = size(file)
                // the first always goes when nothing is in flight
                if count > 0 && (narrow || bytes + n > ShareCore.windowBytes) {
                    break
                }
                if self.upload(k, file, after: delay) {
                    put += 1
                    bytes += n
                    count += 1
                }
            }
            if busy.isEmpty && put == 0 {
                if self.writes { self.settle() } else { self.letGo() }
            }
            done?(put > 0 || !busy.isEmpty)
        }
    }

    /// `pump` for a caller that may wait (the sheet's last step, off the main thread).
    func pumpNow() -> Bool {
        let sem = DispatchSemaphore(value: 0)
        var ok = false
        pump { ok = $0; sem.signal() }
        return sem.wait(timeout: .now() + 20) == .success && ok
    }

    /// The sheet's process lets go of the share's session as soon as it has nothing left to do
    /// (done heard, or nothing in flight and nothing to put up), so the app can take it over:
    /// iOS lets only one process at a time hold a background session.
    private func letGo() {
        lock.lock()
        defer { lock.unlock() }
        guard !closed else { return }
        closed = true
        session.finishTasksAndInvalidate()
    }

    /// Whether this uploader's session has ended (closed here, or iOS ended it).
    var isClosed: Bool {
        lock.lock()
        defer { lock.unlock() }
        return closed
    }

    /// Cancels everything and ends the session for good.
    func close() {
        lock.lock()
        defer { lock.unlock() }
        closed = true
        session.invalidateAndCancel()
    }

    @discardableResult
    private func upload(_ k: Int, _ file: URL, after delay: TimeInterval = 0) -> Bool {
        guard let status = ShareCore.readStatus(id), let token = ShareCore.token(),
            let url = URL(string: status.base + "/api/share")
        else { return false }
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        req.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        // made under the same lock close() invalidates under: never a task on an ended session
        lock.lock()
        defer { lock.unlock() }
        guard !closed else { return false }
        let task = session.uploadTask(with: req, fromFile: file)
        task.taskDescription = "\(k)"
        if delay > 0 { task.earliestBeginDate = Date().addingTimeInterval(delay) }
        queued.insert(k)
        started[task.taskIdentifier] = Date()
        task.resume()
        return true
    }

    /// Nothing in flight, nothing left to send, and no `done`: the share failed, with the last
    /// reason heard. Retry sends what the box still lacks.
    private func settle() {
        ShareCore.updateStatus(id) { s in
            guard s.state == "sending" else { return }
            s.state = "failed"
            s.error = s.error ?? "not sent"
        }
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        lock.lock()
        answers[dataTask.taskIdentifier, default: Data()].append(data)
        lock.unlock()
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        let k = task.taskDescription.flatMap(Int.init)
        lock.lock()
        let body = answers.removeValue(forKey: task.taskIdentifier) ?? Data()
        // how long the task lived; one this process did not make: unknown (not quick)
        let lived = started.removeValue(forKey: task.taskIdentifier).map { Date().timeIntervalSince($0) }
        if let k { queued.remove(k) }
        lock.unlock()
        guard let k else { return }
        // another process holds this session (-996): no answer from the box, nothing was sent;
        // never a try, never 'no connection'
        let failure = (error as NSError?)?.code
        if (error as NSError?)?.domain == NSURLErrorDomain,
            failure == NSURLErrorBackgroundSessionInUseByAnotherProcess
        {
            // iOS may end only the tasks and not the session: the same as a session held elsewhere
            heldElsewhere()
            return
        }
        // one task dropped while the session lives on (-997): not a try; the piece goes again
        // through the window in 30 s, so it is not left in nobody's hands
        if (error as NSError?)?.domain == NSURLErrorDomain,
            failure == NSURLErrorBackgroundSessionWasDisconnected
        {
            if !isClosed { pump(after: 30) }
            return
        }
        // cancelled here on purpose (Retry, Forget, Reset): not an answer; after Retry the window
        // fills again (a share forgotten or ended has nothing to pump)
        if (error as NSError?)?.code == NSURLErrorCancelled {
            if writes { pump() }
            return
        }
        let code = (task.response as? HTTPURLResponse)?.statusCode ?? 0
        let json = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any] ?? [:]
        heard(k: k, code: error == nil ? code : 0, json: json, lived: lived)
    }

    /// The session ended. Held by another process (-996): `dead` tells the app. Whatever the
    /// cause, iOS's wake-up completion is called, so a session made in handleEvents that dies
    /// does not leave iOS waiting.
    func urlSession(_ session: URLSession, didBecomeInvalidWithError error: Error?) {
        DispatchQueue.main.async { self.finished?(); self.finished = nil }
        let code = (error as NSError?)?.code
        guard (error as NSError?)?.domain == NSURLErrorDomain,
            code == NSURLErrorBackgroundSessionInUseByAnotherProcess
        else { return }
        heldElsewhere()
    }

    /// Another process holds this share's session (-996, of the session or of a task): this
    /// uploader is done for; the app hears it once through `dead` and looks again later.
    private func heldElsewhere() {
        lock.lock()
        closed = true
        let first = !deadTold
        let tell = first ? dead : nil
        deadTold = true
        // iOS may have ended only the tasks: end this session too (letting the rest finish, not
        // cancelling), so the next uploader is the only session of that identifier here
        if first { session?.finishTasksAndInvalidate() }
        lock.unlock()
        NSLog("femme share: a share's session is held elsewhere, looking again later")
        tell?()
    }

    /// iOS has handed over every event: the next pieces go up first, then iOS hears we are done
    /// (it may put the app to sleep right after).
    func urlSessionDidFinishEvents(forBackgroundURLSession session: URLSession) {
        pump { _ in
            DispatchQueue.main.async { self.finished?(); self.finished = nil }
        }
    }

    /// What one piece's answer means for the share.
    private func heard(k: Int, code: Int, json: [String: Any], lived: TimeInterval? = nil) {
        let ok = json["ok"] as? Bool == true
        guard writes else {
            // the sheet's process: remembers what the box has and puts up the next, writes nothing
            guard code == 200, ok else {
                // refused (not paired, chat closed, too big, box too old): put nothing more up and
                // let go of the session, so the app can ask and hear the reason itself
                if [401, 403, 404, 413, 415].contains(code) {
                    lock.lock()
                    overHere = true
                    lock.unlock()
                    pump()
                    return
                }
                // cut, busy or the box's own trouble: the same piece again in 30 s, through pump,
                // so the window and 'narrow' hold for it too (after a cut one at a time here as
                // well) and it is in flight when the sheet is gone and the app hears its answer
                if [0, 408, 502].contains(code) {
                    lock.lock()
                    narrowHere = true
                    lock.unlock()
                }
                if [0, 408, 429].contains(code) || code >= 500 { pump(after: 30) }
                return
            }
            lock.lock()
            if json["done"] as? Bool == true {
                overHere = true
                // said for the app: the share's 'done' file, the sheet's own (status.json is the
                // app's); the app finds it and marks the share sent without a POST
                if let mark = ShareCore.doneMark(id) { try? ShareCore.writeWhole(Data(), to: mark) }
            } else if let missing = json["missing"] as? [Int],
                let pieces = ShareCore.readStatus(id)?.pieces
            {
                heardHere = Set(0..<pieces).subtracting(missing)
            } else {
                heardHere.insert(k)
            }
            lock.unlock()
            pump()
            return
        }
        var wait: TimeInterval = 0
        var stop = false
        var cut = false
        let isDone = code == 200 && ok && json["done"] as? Bool == true
        ShareCore.updateStatus(id) { s in
            // a late `done` still counts after the share was given up
            guard s.state == "sending" || (s.state == "failed" && isDone) else { return }
            func hold(_ why: String) {
                s.held = Array(Set(s.held ?? []).union([k])).sorted()
                s.error = why
            }
            switch code {
            case 200 where isDone:
                s.state = "sent"
                s.have = s.pieces
                s.error = nil
                s.narrow = nil
            case 200 where ok:
                var acked = Set(s.acked ?? []).union([k])
                if let missing = json["missing"] as? [Int] {
                    acked = Set(0..<s.pieces).subtracting(missing)
                }
                s.acked = acked.sorted()
                s.have = json["have"] as? Int ?? acked.count
            case 401:
                s.state = "refused"; s.error = "not paired"
            case 403:
                s.state = "refused"; s.error = "chat closed"
            case 413:
                s.state = "refused"; s.error = "too big"
            case 404, 415:
                // a box without the route: 404, or 415 from an older one's catch-all
                s.state = "failed"; s.error = "box too old"; stop = true
            case 507:
                s.state = "failed"; s.error = "box disk full"; stop = true
            case 0, 408, 502:
                // cut off on the way: a try (only one per 10 s, so a task that dies at once does
                // not use them up), and from now on one piece at a time
                s.narrow = true
                let now = Int(Date().timeIntervalSince1970)
                var tries = s.tries ?? [:]
                var n = tries["\(k)"] ?? 0
                if now - (s.lastCut ?? 0) >= 10 {
                    n += 1
                    s.lastCut = now
                }
                cut = true
                tries["\(k)"] = n
                s.tries = tries
                if n <= 5 { wait = 30 } else { hold("no connection") }
            case 429:
                // the box is busy with other pieces: not a try; waits longer each time
                var waits = s.waits ?? [:]
                let n = (waits["\(k)"] ?? 0) + 1
                waits["\(k)"] = n
                s.waits = waits
                if n <= 30 {
                    wait = min(30 * pow(2, Double(min(n, 10) - 1)), 900)
                } else {
                    hold("box busy")
                }
            default:
                // 409, 500, 503, or a 200 without ok: the box says send again; a few times
                var tries = s.tries ?? [:]
                let n = (tries["\(k)"] ?? 0) + 1
                tries["\(k)"] = n
                s.tries = tries
                if n <= 5 { wait = 30 } else { hold("not sent") }
            }
        }
        guard let s = ShareCore.readStatus(id) else { return }
        if s.state == "sent" || s.state == "refused" || stop {
            session.getAllTasks { $0.forEach { $0.cancel() } }
            if s.state != "failed" {
                for (_, url) in ShareCore.pieceFiles(id) { try? FileManager.default.removeItem(at: url) }
            }
        } else if s.state == "sending" {
            // the piece goes again through pump, which keeps to the window (one at a time when
            // narrow); the wait goes with what it puts up, so iOS keeps it also while the app
            // sleeps.
            // a task that died at once (lived under 2 s): earliestBeginDate does not hold it, so it
            // waits in the app; any other cut, also when several end together, goes to iOS
            if cut, let lived, lived < 2 {
                DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + wait) {
                    self.pump()
                }
            } else {
                pump(after: wait)
            }
        }
        // the piece's number and the answer only: no id, no chat, no name
        NSLog("femme share: piece %ld of a share answered %ld", k, code)
    }
}
