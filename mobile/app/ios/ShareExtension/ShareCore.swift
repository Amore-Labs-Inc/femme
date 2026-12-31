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
    /// How long iOS may take to send one piece before it counts as failed: under the 24 hours the
    /// box remembers a delivered id, so a piece iOS sends late can never deliver a share twice.
    /// After that only Retry sends it again.
    static let pieceTimeout: TimeInterval = 20 * 3600
    /// How long a sent share's status is kept.
    static let keepSent: TimeInterval = 7 * 24 * 3600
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
            var body = frame(try meta(["k": k, "file": c.file, "at": c.at]))
            if c.len > 0 {
                let h = try handles[c.file] ?? FileHandle(forReadingFrom: files[c.file].url)
                handles[c.file] = h
                try h.seek(toOffset: UInt64(c.at))
                guard let bytes = try h.read(upToCount: c.len), bytes.count == c.len else {
                    throw CocoaError(.fileReadCorruptFile)
                }
                body.append(bytes)
            }
            try writeWhole(body, to: dir.appendingPathComponent("p-\(k)"))
        }
        return cuts.count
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
final class ShareUploader: NSObject, URLSessionDataDelegate {
    let id: String
    /// Whether this process writes the share's status: the app's native part does; the extension
    /// writes status.json once, before the first upload, and never again (FORMATS.md).
    let writes: Bool
    private(set) var session: URLSession!
    private var answers: [Int: Data] = [:]
    private let lock = NSLock()
    /// Called once iOS has handed over every event of this session (the app's wake-up).
    var finished: (() -> Void)?

    init(id: String, writes: Bool = true) {
        self.id = id
        self.writes = writes
        super.init()
        let config = URLSessionConfiguration.background(
            withIdentifier: ShareCore.sessionPrefix + id)
        config.sharedContainerIdentifier = ShareCore.group
        config.sessionSendsLaunchEvents = true
        config.isDiscretionary = false
        config.timeoutIntervalForResource = ShareCore.pieceTimeout
        session = URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }

    /// Queues every piece file still in the share's folder. `false` when there is none, or no
    /// token or box to send to.
    @discardableResult
    func sendAll() -> Bool {
        guard let status = ShareCore.readStatus(id), let token = ShareCore.token(),
            let url = URL(string: status.base + "/api/share")
        else { return false }
        let pieces = ShareCore.pieceFiles(id)
        for (k, file) in pieces.sorted(by: { $0.key < $1.key }) {
            var req = URLRequest(url: url)
            req.httpMethod = "POST"
            req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
            req.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
            let task = session.uploadTask(with: req, fromFile: file)
            task.taskDescription = "\(k)"
            task.resume()
        }
        return !pieces.isEmpty
    }

    /// Whether iOS still carries any of this share's pieces.
    func hasTasks(_ answer: @escaping (Bool) -> Void) {
        session.getAllTasks { answer(!$0.isEmpty) }
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        lock.lock()
        answers[dataTask.taskIdentifier, default: Data()].append(data)
        lock.unlock()
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        lock.lock()
        let body = answers.removeValue(forKey: task.taskIdentifier) ?? Data()
        lock.unlock()
        guard let k = task.taskDescription.flatMap(Int.init) else { return }
        // cancelled here on purpose (Retry, Forget, Reset): not an answer
        if (error as NSError?)?.code == NSURLErrorCancelled { return }
        let code = (task.response as? HTTPURLResponse)?.statusCode ?? 0
        let json = (try? JSONSerialization.jsonObject(with: body)) as? [String: Any] ?? [:]
        heard(k: k, code: error == nil ? code : 0, json: json)
    }

    func urlSessionDidFinishEvents(forBackgroundURLSession session: URLSession) {
        DispatchQueue.main.async { self.finished?(); self.finished = nil }
    }

    /// What one piece's answer means for the share.
    private func heard(k: Int, code: Int, json: [String: Any]) {
        guard writes else { return }
        let piece = ShareCore.shareDir(id)?.appendingPathComponent("p-\(k)")
        var again = false
        ShareCore.updateStatus(id) { s in
            guard s.state == "sending" || s.state == "failed" else { return }
            switch code {
            case 200 where json["done"] as? Bool == true:
                s.state = "sent"
                s.have = s.pieces
                s.error = nil
            case 200:
                if let piece { try? FileManager.default.removeItem(at: piece) }
                s.have = max(s.have, json["have"] as? Int ?? s.have)
                s.state = "sending"
            case 401:
                s.state = "refused"; s.error = "not paired"
            case 403:
                s.state = "refused"; s.error = "chat closed"
            case 413:
                s.state = "refused"; s.error = "too big"
            case 404:
                s.state = "failed"; s.error = "box too old"
            case 507:
                s.state = "failed"; s.error = "box disk full"
            case 0:
                s.state = "failed"; s.error = "no connection"
            default:
                // 409, 429, 500, 503: the box says send again; a few times, then failed.
                var tries = s.tries ?? [:]
                let n = (tries["\(k)"] ?? 0) + 1
                tries["\(k)"] = n
                s.tries = tries
                if n <= 5 {
                    again = true
                } else {
                    s.state = "failed"; s.error = "not sent"
                }
            }
        }
        guard let s = ShareCore.readStatus(id) else { return }
        if s.state == "sent" || s.state == "refused" {
            for (_, url) in ShareCore.pieceFiles(id) { try? FileManager.default.removeItem(at: url) }
        }
        if again, s.state == "sending" { sendOne(k) }
        // the piece's number and the answer only: no id, no chat, no name
        NSLog("femme share: piece %ld of a share answered %ld", k, code)
    }

    private func sendOne(_ k: Int) {
        guard let status = ShareCore.readStatus(id), let token = ShareCore.token(),
            let url = URL(string: status.base + "/api/share"),
            let file = ShareCore.pieceFiles(id)[k]
        else { return }
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        req.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        let task = session.uploadTask(with: req, fromFile: file)
        task.taskDescription = "\(k)"
        task.earliestBeginDate = Date().addingTimeInterval(30)
        task.resume()
    }
}
