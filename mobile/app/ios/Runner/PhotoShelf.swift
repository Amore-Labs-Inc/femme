import Flutter
import Photos
import PhotosUI
import UIKit

/// The newest photos for the tray under the message box (`lib/ui/photos/library.dart`).
///
/// Written here and not taken from a package: this one hands out an edited photo as it was edited,
/// reads only what is on the screen of a library of any size, and answers with a small picture
/// at once when the phone has one. Nothing is read before the owner said yes to iOS's question.
final class PhotoShelf: NSObject, PHPhotoLibraryChangeObserver {
  /// Lives as long as the app; the messenger holds the handler and the handler holds the shelf.
  static func register(with messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "femme/photos", binaryMessenger: messenger)
    let shelf = PhotoShelf(channel)
    channel.setMethodCallHandler { call, result in shelf.handle(call, result) }
  }

  private let channel: FlutterMethodChannel
  private let images = PHCachingImageManager()
  /// One after the other: a rough picture never comes after its sharp one.
  private let packing = DispatchQueue(label: "femme.photos.small", qos: .userInitiated)
  private var all: PHFetchResult<PHAsset>?
  private var isWatching = false
  /// What is being made, to be stopped: small pictures by photo, whole files by pick.
  private var small: [String: PHImageRequestID] = [:]
  private var whole: [String: Whole] = [:]

  private init(_ channel: FlutterMethodChannel) {
    self.channel = channel
  }

  private func handle(_ call: FlutterMethodCall, _ result: @escaping FlutterResult) {
    let args = call.arguments as? [String: Any] ?? [:]
    let id = args["id"] as? String ?? ""
    switch call.method {
    case "access":
      result(word(PHPhotoLibrary.authorizationStatus(for: .readWrite)))
    case "ask":
      PHPhotoLibrary.requestAuthorization(for: .readWrite) { status in
        DispatchQueue.main.async { result(self.word(status)) }
      }
    case "choose":
      choose(result)
    case "open":
      result(open())
    case "list":
      result(list(from: args["from"] as? Int ?? 0, count: args["count"] as? Int ?? 0))
    case "small":
      picture(id, side: args["side"] as? Int ?? 240, result)
    case "stopSmall":
      if let request = small.removeValue(forKey: id) { images.cancelImageRequest(request) }
      result(nil)
    case "whole":
      file(id, pick: args["pick"] as? String ?? id, result)
    case "stopWhole":
      whole[args["pick"] as? String ?? ""]?.stop()
      result(nil)
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  private func word(_ status: PHAuthorizationStatus) -> String {
    switch status {
    case .authorized: return "all"
    case .limited: return "some"
    case .notDetermined: return "unasked"
    default: return "none"
    }
  }

  // MARK: the list

  private func open() -> Int {
    let status = PHPhotoLibrary.authorizationStatus(for: .readWrite)
    guard status == .authorized || status == .limited else { return 0 }
    if !isWatching {
      isWatching = true
      PHPhotoLibrary.shared().register(self)
    }
    let options = PHFetchOptions()
    options.sortDescriptors = [NSSortDescriptor(key: "creationDate", ascending: false)]
    options.predicate = NSPredicate(
      format: "mediaType == %d || mediaType == %d",
      PHAssetMediaType.image.rawValue, PHAssetMediaType.video.rawValue)
    let found = PHAsset.fetchAssets(with: options)
    all = found
    return found.count
  }

  /// Only the asked part is read: the result itself holds no photos.
  private func list(from: Int, count: Int) -> [[String: Any]] {
    guard let all = all, from >= 0, from < all.count, count > 0 else { return [] }
    return (from..<min(all.count, from + count)).map { i in
      let asset = all.object(at: i)
      var one: [String: Any] = ["id": asset.localIdentifier]
      if asset.mediaType == .video { one["seconds"] = Int(asset.duration.rounded()) }
      if let at = asset.creationDate { one["at"] = Int(at.timeIntervalSince1970 * 1000) }
      return one
    }
  }

  func photoLibraryDidChange(_ change: PHChange) {
    DispatchQueue.main.async {
      guard let all = self.all, let news = change.changeDetails(for: all) else { return }
      self.all = news.fetchResultAfterChanges
      self.channel.invokeMethod("changed", arguments: news.fetchResultAfterChanges.count)
    }
  }

  /// iOS's own sheet to give FEMME more photos, where it was given only some.
  private func choose(_ result: @escaping FlutterResult) {
    let window = UIApplication.shared.connectedScenes
      .compactMap { ($0 as? UIWindowScene)?.windows.first { $0.isKeyWindow } }.first
    guard var top = window?.rootViewController else { return result(nil) }
    while let next = top.presentedViewController { top = next }
    PHPhotoLibrary.shared().presentLimitedLibraryPicker(from: top) { _ in
      DispatchQueue.main.async { result(nil) }
    }
  }

  private func asset(_ id: String) -> PHAsset? {
    PHAsset.fetchAssets(withLocalIdentifiers: [id], options: nil).firstObject
  }

  // MARK: small pictures

  /// Answers with the first picture there is; a sharper one that comes later goes as "sharper".
  private func picture(_ id: String, side: Int, _ result: @escaping FlutterResult) {
    guard let asset = asset(id) else { return result(nil) }
    let options = PHImageRequestOptions()
    options.deliveryMode = .opportunistic
    options.resizeMode = .fast
    options.isNetworkAccessAllowed = true
    var isAnswered = false
    var isDone = false
    let size = CGSize(width: side, height: side)
    let request = images.requestImage(
      for: asset, targetSize: size, contentMode: .aspectFill, options: options
    ) { image, info in
      // on the main thread, the first time perhaps before the request has its number
      let isRough = info?[PHImageResultIsDegradedKey] as? Bool ?? false
      let isStopped = info?[PHImageCancelledKey] as? Bool ?? false
      if !isRough {
        isDone = true
        self.small.removeValue(forKey: id)
      }
      let isFirst = !isAnswered
      isAnswered = isAnswered || image != nil || !isRough
      guard let image = image, !isStopped else {
        if isFirst && isAnswered { result(nil) }
        return
      }
      self.packing.async {
        let data = image.jpegData(compressionQuality: 0.8)
        DispatchQueue.main.async {
          let bytes = data.map { FlutterStandardTypedData(bytes: $0) }
          if isFirst {
            result(bytes.map { ["bytes": $0, "sharp": !isRough] as [String: Any] })
          } else if let bytes = bytes {
            self.channel.invokeMethod("sharper", arguments: ["id": id, "bytes": bytes])
          }
        }
      }
    }
    if !isDone { small[id] = request }
  }

  // MARK: the whole file

  /// Writes the photo or video as it looks in Photos (edited: the edited one) to a file of its
  /// own and answers with its path and name. What lies in iCloud is fetched, with its progress.
  private func file(_ id: String, pick: String, _ result: @escaping FlutterResult) {
    guard let asset = asset(id) else {
      return result(FlutterError(code: "gone", message: "it is no longer in Photos", details: nil))
    }
    let all = PHAssetResource.assetResources(for: asset)
    let kinds: [PHAssetResourceType] =
      asset.mediaType == .video ? [.fullSizeVideo, .video] : [.fullSizePhoto, .photo]
    guard let resource = kinds.lazy.compactMap({ kind in all.first { $0.type == kind } }).first
    else {
      return result(FlutterError(code: "gone", message: "Photos has no file of it", details: nil))
    }
    // an edited one is called "FullSizeRender": it keeps its own name with the new ending
    let first = all.first { $0.type == .photo || $0.type == .video } ?? resource
    let stem = (first.originalFilename as NSString).deletingPathExtension
    let ending = (resource.originalFilename as NSString).pathExtension
    let name = ending.isEmpty ? stem : "\(stem).\(ending)"
    let path = FileManager.default.temporaryDirectory
      .appendingPathComponent("pick-\(UUID().uuidString)")
    let work = Whole(resource, to: path) { [weak self] part in
      self?.channel.invokeMethod("part", arguments: ["pick": pick, "part": part])
    } end: { [weak self] error in
      self?.whole.removeValue(forKey: pick)
      if let error = error {
        try? FileManager.default.removeItem(at: path)
        result(FlutterError(code: "read", message: error, details: nil))
      } else {
        result(["path": path.path, "name": name])
      }
    }
    whole[pick] = work
    work.start()
  }
}

/// One file on its way out of Photos. It can be stopped, and none grows past what a message takes.
private final class Whole {
  /// `maxFileBytes` of the app: a larger one is refused there, so no more than this is written.
  private static let most = 64 * 1024 * 1024 + 1

  private let resource: PHAssetResource
  private let path: URL
  private let part: (Double) -> Void
  private let end: (String?) -> Void
  private var request: PHAssetResourceDataRequestID?
  private var handle: FileHandle?
  private var size = 0
  private var isOver = false
  /// Photos hands the pieces over on a thread of its own, one after the other.
  private let queue = DispatchQueue(label: "femme.photos.whole")

  init(
    _ resource: PHAssetResource, to path: URL, part: @escaping (Double) -> Void,
    end: @escaping (String?) -> Void
  ) {
    self.resource = resource
    self.path = path
    self.part = part
    self.end = end
  }

  func start() {
    guard FileManager.default.createFile(atPath: path.path, contents: nil),
      let handle = try? FileHandle(forWritingTo: path)
    else { return finish("no room on the phone") }
    self.handle = handle
    let options = PHAssetResourceRequestOptions()
    options.isNetworkAccessAllowed = true
    options.progressHandler = { [weak self] value in
      DispatchQueue.main.async {
        guard let self = self, !self.isOver else { return }
        self.part(value)
      }
    }
    request = PHAssetResourceManager.default().requestData(
      for: resource, options: options,
      dataReceivedHandler: { [weak self] data in self?.queue.sync { self?.write(data) } },
      completionHandler: { [weak self] error in
        DispatchQueue.main.async { self?.finish(error?.localizedDescription) }
      })
  }

  private func write(_ data: Data) {
    guard size < Whole.most else { return }
    size += data.count
    do {
      try handle?.write(contentsOf: data)
    } catch {
      DispatchQueue.main.async { self.stop("no room on the phone") }
    }
    if size >= Whole.most {
      // enough to be refused by its size
      DispatchQueue.main.async { self.stop(nil) }
    }
  }

  func stop() { stop("stopped") }

  private func stop(_ why: String?) {
    guard !isOver else { return }
    if let request = request { PHAssetResourceManager.default().cancelDataRequest(request) }
    finish(why)
  }

  private func finish(_ error: String?) {
    guard !isOver else { return }
    isOver = true
    queue.sync {
      try? handle?.close()
      handle = nil
    }
    end(error)
  }
}
