// Share > FEMME: a small sheet with what is being sent, whom to send it to (the box's managers and
// newest chats, from targets.json), a line for words, Send and Cancel. Send cuts the share into
// pieces in the App Group and hands them to a background upload; the sheet closes at once and iOS
// carries the upload on, also with FEMME closed (ShareCore.swift).

import QuickLookThumbnailing
import UIKit
import UniformTypeIdentifiers

final class ShareViewController: UIViewController, UITableViewDataSource, UITableViewDelegate,
    UISearchBarDelegate
{
    private var targets: ShareCore.Targets?
    /// The rows: every manager first, then the newest chats (targets.json's order), filtered by
    /// the search line.
    private var shown: [ShareCore.Target] = []
    /// The chat ticked: the one shared to last; none the first time, and Send stays grey until
    /// one is chosen, so nothing goes to a wrong chat.
    private var chosen: String?
    private let search = UISearchBar()
    /// Set by Send until it failed: no second Send (a new id: the box could not know it as the
    /// same), no change of chat, no refresh over 'Preparing…'.
    private var preparing = false
    private var files: [ShareCore.FileIn] = []
    private var texts: [String] = []
    private var stage: URL?
    private var loading = 0
    /// Attachments that could not be read: said, not dropped without a word.
    private var unread = 0
    /// The box's TEXT_MAX: most bytes of words in one share.
    private static let textMax = 32 << 10

    private let summary = UILabel()
    private let thumbs = UIStackView()
    private let words = UITextField()
    private let table = UITableView(frame: .zero, style: .insetGrouped)
    private let note = UILabel()
    private var sendButton: UIBarButtonItem!
    private let sendControl = UIButton(type: .system)

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemGroupedBackground
        title = "FEMME"
        navigationItem.leftBarButtonItem = UIBarButtonItem(
            barButtonSystemItem: .cancel, target: self, action: #selector(cancel))
        // the app's own Send: the deep pink with white in light, the neon with the app's dark
        // ink in dark (lib/ui/theme.dart deepC / onDeepC)
        var look = UIButton.Configuration.filled()
        look.title = "Send"
        look.cornerStyle = .capsule
        look.baseBackgroundColor = .femmeDeep
        look.baseForegroundColor = .femmeOnDeep
        sendControl.configuration = look
        sendControl.addTarget(self, action: #selector(send), for: .touchUpInside)
        sendButton = UIBarButtonItem(customView: sendControl)
        setSend(false)
        navigationItem.rightBarButtonItem = sendButton

        summary.font = .preferredFont(forTextStyle: .subheadline)
        summary.textColor = .secondaryLabel
        summary.numberOfLines = 2
        summary.text = "Reading what you share…"
        thumbs.axis = .horizontal
        thumbs.spacing = 6
        // a spacer last takes the rest of the row, so each picture stays a 56 pt square (with one
        // picture the row stretched it over the whole width)
        let rest = UIView()
        rest.setContentHuggingPriority(.init(1), for: .horizontal)
        thumbs.addArrangedSubview(rest)
        // readable in light and dark, as round as the list below
        words.attributedPlaceholder = NSAttributedString(
            string: "Add words (optional)",
            attributes: [.foregroundColor: UIColor.secondaryLabel])
        words.borderStyle = .none
        words.backgroundColor = .secondarySystemGroupedBackground
        words.layer.cornerRadius = 22
        words.layer.cornerCurve = .continuous
        words.leftView = UIView(frame: CGRect(x: 0, y: 0, width: 16, height: 44))
        words.leftViewMode = .always
        words.heightAnchor.constraint(equalToConstant: 44).isActive = true
        words.clearButtonMode = .whileEditing
        words.addTarget(self, action: #selector(typed), for: .editingChanged)
        note.numberOfLines = 0
        note.textAlignment = .center
        note.textColor = .secondaryLabel
        note.isHidden = true
        table.dataSource = self
        table.delegate = self
        table.keyboardDismissMode = .onDrag

        let top = UIStackView(arrangedSubviews: [thumbs, summary, words])
        top.axis = .vertical
        top.spacing = 10
        for v in [top, table, note] {
            v.translatesAutoresizingMaskIntoConstraints = false
            view.addSubview(v)
        }
        let g = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            top.topAnchor.constraint(equalTo: g.topAnchor, constant: 12),
            top.leadingAnchor.constraint(equalTo: g.leadingAnchor, constant: 16),
            top.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -16),
            thumbs.heightAnchor.constraint(equalToConstant: 56),
            table.topAnchor.constraint(equalTo: top.bottomAnchor, constant: 8),
            table.leadingAnchor.constraint(equalTo: g.leadingAnchor),
            table.trailingAnchor.constraint(equalTo: g.trailingAnchor),
            // ends above the keyboard, so that the last rows can be reached while searching
            // (without one the guide ends at the safe area)
            table.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
            note.centerYAnchor.constraint(equalTo: table.centerYAnchor),
            note.leadingAnchor.constraint(equalTo: g.leadingAnchor, constant: 24),
            note.trailingAnchor.constraint(equalTo: g.trailingAnchor, constant: -24),
        ])

        targets = ShareCore.targets()
        if targets == nil {
            stop("Open FEMME once to set up sharing.")
        } else if ShareCore.token() == nil {
            stop("Open FEMME and pair it with your box first.")
        } else {
            let all = targets!.targets
            let last = ShareCore.lastTarget()
            chosen = all.contains { $0.sid == last } ? last : nil
            let hasMore = all.contains { $0.more == true }
            if all.count > 10 || hasMore {
                search.placeholder = hasMore ? "Search all chats" : "Search"
                search.searchBarStyle = .minimal
                search.delegate = self
                search.sizeToFit()
                table.tableHeaderView = search
            }
            filter("")
            load()
        }
    }

    /// Send on or off (a custom view does not follow its bar item's isEnabled).
    private func setSend(_ on: Bool) {
        sendButton.isEnabled = on
        sendControl.isEnabled = on
    }

    /// Only Cancel is left, with why.
    private func stop(_ why: String) {
        note.text = why
        note.isHidden = false
        table.isHidden = true
        words.isHidden = true
        summary.isHidden = true
        setSend(false)
    }

    // MARK: what is shared

    /// Copies every attachment into a staging folder in the App Group (a clone on APFS, so a big
    /// video costs no second copy) and collects links and text.
    private func load() {
        guard let out = ShareCore.outbox() else {
            stop("FEMME cannot share from here yet: update the app.")
            return
        }
        let dir = out.appendingPathComponent(".stage-" + ShareCore.ulid(), isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        stage = dir
        let items = (extensionContext?.inputItems as? [NSExtensionItem]) ?? []
        let providers = items.flatMap { $0.attachments ?? [] }
        for p in providers {
            if p.hasItemConformingToTypeIdentifier(UTType.url.identifier),
                !p.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier)
            {
                begin()
                p.loadItem(forTypeIdentifier: UTType.url.identifier) { item, _ in
                    if let u = item as? URL { self.addText(u.absoluteString) }
                    self.end()
                }
            } else if p.hasItemConformingToTypeIdentifier(UTType.plainText.identifier),
                p.registeredTypeIdentifiers.count == 1
                    || !p.hasItemConformingToTypeIdentifier(UTType.data.identifier)
            {
                begin()
                p.loadItem(forTypeIdentifier: UTType.plainText.identifier) { item, _ in
                    if let t = item as? String { self.addText(t) }
                    self.end()
                }
            } else {
                let type =
                    [UTType.movie, .image, .data].first {
                        p.hasItemConformingToTypeIdentifier($0.identifier)
                    } ?? .data
                begin()
                p.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, _ in
                    if let url {
                        self.addFile(url, suggested: p.suggestedName, into: dir)
                    } else {
                        self.couldNotRead()
                    }
                    self.end()
                }
            }
        }
        if providers.isEmpty { refresh() }
    }

    private func begin() { loading += 1 }

    private func end() {
        DispatchQueue.main.async {
            self.loading -= 1
            if self.loading == 0 { self.refresh() }
        }
    }

    private func addText(_ t: String) {
        DispatchQueue.main.async { self.texts.append(t) }
    }

    /// Runs on the provider's queue while `url` is valid: the file is cloned into the stage.
    private func addFile(_ url: URL, suggested: String?, into dir: URL) {
        let name = url.lastPathComponent.isEmpty ? (suggested ?? "file") : url.lastPathComponent
        let dest = dir.appendingPathComponent(ShareCore.ulid() + "-" + String(name.suffix(120)))
        do {
            try FileManager.default.copyItem(at: url, to: dest)
            let size = Int64((try? dest.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0)
            let thumb = UIImage(contentsOfFile: dest.path)?.preparingThumbnail(of: CGSize(width: 112, height: 112))
            DispatchQueue.main.async {
                self.files.append(ShareCore.FileIn(url: dest, name: name, size: size))
                if let thumb { self.addThumb(thumb) }
            }
            if thumb == nil, UTType(filenameExtension: dest.pathExtension)?.conforms(to: .movie) == true {
                // a video: its picture comes from Quick Look, a little later
                let ask = QLThumbnailGenerator.Request(
                    fileAt: dest, size: CGSize(width: 56, height: 56),
                    scale: 3, representationTypes: .thumbnail)
                QLThumbnailGenerator.shared.generateBestRepresentation(for: ask) { rep, _ in
                    guard let image = rep?.uiImage else { return }
                    DispatchQueue.main.async { self.addThumb(image) }
                }
            }
        } catch {
            NSLog("femme share: an attachment could not be read")
            couldNotRead()
        }
    }

    /// One square picture in the row, at most 6 (the spacer stays last).
    private func addThumb(_ image: UIImage) {
        guard thumbs.arrangedSubviews.count < 7 else { return }
        let v = UIImageView(image: image)
        v.contentMode = .scaleAspectFill
        v.clipsToBounds = true
        v.layer.cornerRadius = 6
        v.widthAnchor.constraint(equalToConstant: 56).isActive = true
        v.heightAnchor.constraint(equalToConstant: 56).isActive = true
        thumbs.insertArrangedSubview(v, at: thumbs.arrangedSubviews.count - 1)
        thumbs.isHidden = false
    }

    private func couldNotRead() {
        DispatchQueue.main.async { self.unread += 1 }
    }

    /// The words and the shared links as they go: typed words first.
    private func fullText() -> String {
        let typed = words.text?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return ([typed] + texts).filter { !$0.isEmpty }.joined(separator: "\n")
    }

    @objc private func typed() {
        if loading == 0 { refresh() }
    }

    private func refresh() {
        if preparing { return }
        let bytes = files.reduce(Int64(0)) { $0 + $1.size }
        var parts: [String] = []
        if !files.isEmpty {
            parts.append("\(files.count) \(files.count == 1 ? "file" : "files"), "
                + ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file))
        }
        if !texts.isEmpty { parts.append(texts.count == 1 ? "a link or text" : "\(texts.count) links or texts") }
        if unread > 0 { parts.append("\(unread) could not be read") }
        thumbs.isHidden = thumbs.arrangedSubviews.count <= 1
        if fullText().utf8.count > Self.textMax {
            summary.text = "Too many words: FEMME takes at most 32 KB of text at once."
            setSend(false)
        } else if files.count > ShareCore.filesMax {
            summary.text = "Too many files: FEMME takes at most \(ShareCore.filesMax) at once."
            setSend(false)
        } else if bytes > ShareCore.bytesMax {
            summary.text = "Too big: FEMME takes at most 1 GB at once."
            setSend(false)
        } else if files.isEmpty && texts.isEmpty && (words.text ?? "").isEmpty {
            summary.text = unread > 0 ? "FEMME could not read what you share." : "Nothing here FEMME can send."
            setSend(false)
        } else {
            // the chat it goes to, named: the ticked row may be filtered away or far down
            let what = parts.isEmpty ? "Your words" : parts.joined(separator: " and ")
            let to = targets?.targets.first { $0.sid == chosen }?.name
            summary.text = to.map { "\(what) to \($0)" } ?? what
            setSend(targets != nil && chosen != nil)
        }
    }

    // MARK: whom to

    /// Managers first, then the rest in targets.json's order (newest first), by the search line.
    /// Without words in it the ones marked `more` are left out, but for the one already ticked.
    private func filter(_ text: String) {
        let all = targets?.targets ?? []
        let q = text.trimmingCharacters(in: .whitespaces)
        let hits =
            q.isEmpty
            ? all.filter { $0.more != true || $0.sid == chosen }
            : all.filter { $0.name.localizedCaseInsensitiveContains(q) }
        shown = hits.filter { $0.kind == "manager" } + hits.filter { $0.kind != "manager" }
        table.reloadData()
    }

    func searchBar(_ searchBar: UISearchBar, textDidChange searchText: String) {
        filter(searchText)
    }

    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int {
        shown.count
    }

    func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? {
        "Send to"
    }

    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell {
        let cell = UITableViewCell(style: .subtitle, reuseIdentifier: nil)
        let t = shown[indexPath.row]
        cell.textLabel?.text = t.name
        cell.detailTextLabel?.text = t.kind == "manager" ? "Manager" : nil
        cell.accessoryType = t.sid == chosen ? .checkmark : .none
        return cell
    }

    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {
        if preparing { return }
        chosen = shown[safe: indexPath.row]?.sid
        tableView.reloadData()
        if loading == 0 { refresh() }
    }

    // MARK: send

    @objc private func cancel() {
        clearStage()
        extensionContext?.cancelRequest(withError: CocoaError(.userCancelled))
    }

    @objc private func send() {
        guard !preparing, let targets,
            let target = targets.targets.first(where: { $0.sid == chosen })
        else {
            return
        }
        preparing = true
        table.isUserInteractionEnabled = false
        search.isUserInteractionEnabled = false
        ShareCore.setLastTarget(target.sid)
        setSend(false)
        // no Cancel while the pieces are cut: the share would go out all the same
        navigationItem.leftBarButtonItem?.isEnabled = false
        words.isEnabled = false
        summary.text = "Preparing…"
        let text = fullText()
        let files = self.files
        DispatchQueue.global(qos: .userInitiated).async {
            let ok = Self.prepare(base: targets.base, target: target, text: text, files: files)
            DispatchQueue.main.async {
                if ok {
                    self.clearStage()
                    self.extensionContext?.completeRequest(returningItems: nil)
                } else {
                    // the staged files stay for another Send; Cancel clears them
                    self.preparing = false
                    self.table.isUserInteractionEnabled = true
                    self.search.isUserInteractionEnabled = true
                    self.summary.text = "Not sent: there is not enough room on this phone."
                    self.navigationItem.leftBarButtonItem?.isEnabled = true
                    self.words.isEnabled = true
                    self.setSend(true)
                }
            }
        }
    }

    /// Writes the share's status and pieces, then hands the pieces to iOS.
    private static func prepare(
        base: String, target: ShareCore.Target, text: String, files: [ShareCore.FileIn]
    ) -> Bool {
        let id = ShareCore.ulid()
        guard let dir = ShareCore.shareDir(id) else { return false }
        do {
            // The pieces first; status.json once, when they are all there, and never again from
            // here: the app's native part writes every later state.
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let now = Int(Date().timeIntervalSince1970)
            let pieces = try ShareCore.writePieces(
                id: id, sid: target.sid, text: text, files: files, into: dir)
            let status = ShareCore.Status(
                id: id, created: now, updated: now, sid: target.sid, target: target.name,
                base: base, files: files.count, bytes: files.reduce(0) { $0 + $1.size },
                pieces: pieces, have: 0, state: "sending", error: nil, tries: nil)
            try ShareCore.writeStatus(status)
        } catch {
            try? FileManager.default.removeItem(at: dir)
            return false
        }
        // the first 32 MB; while the sheet's process lives it puts up the next as the box
        // answers, then the app does. The session is not invalidated: a task made on an
        // invalidated session is a crash, and the session keeps its delegate alive.
        let up = ShareUploader(id: id, writes: false)
        let queued = up.pumpNow()
        if !queued {
            // nothing went: no folder left 'sending' that the app would send later too
            try? FileManager.default.removeItem(at: dir)
        }
        return queued
    }

    private func clearStage() {
        if let stage { try? FileManager.default.removeItem(at: stage) }
        stage = nil
    }
}

extension Array {
    subscript(safe i: Int) -> Element? { indices.contains(i) ? self[i] : nil }
}

/// The extension's entry: the sheet inside a navigation bar (Cancel, FEMME, Send).
@objc(ShareNavigation)
final class ShareNavigation: UINavigationController {
    override init(nibName: String?, bundle: Bundle?) {
        super.init(nibName: nibName, bundle: bundle)
        setViewControllers([ShareViewController()], animated: false)
    }

    required init?(coder: NSCoder) {
        super.init(coder: coder)
        setViewControllers([ShareViewController()], animated: false)
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        // the app's colours, not iOS blue: the tick in the pink of the app's Send
        view.tintColor = .femmeDeep
    }
}

extension UIColor {
    /// The fill of the app's one thing to do (lib/ui/theme.dart `deepC`): 0xB53094 in light, the
    /// neon 0xFF4FB4 in dark.
    static let femmeDeep = UIColor {
        $0.userInterfaceStyle == .dark
            ? UIColor(red: 0xFF / 255, green: 0x4F / 255, blue: 0xB4 / 255, alpha: 1)
            : UIColor(red: 0xB5 / 255, green: 0x30 / 255, blue: 0x94 / 255, alpha: 1)
    }
    /// What stands on it (`onDeepC`): white in light, the app's dark ink 0x1A0F16 in dark.
    static let femmeOnDeep = UIColor {
        $0.userInterfaceStyle == .dark
            ? UIColor(red: 0x1A / 255, green: 0x0F / 255, blue: 0x16 / 255, alpha: 1)
            : .white
    }
}
