/// A message that was sent while its files were still on their way.
library;

import 'dart:async';

import '../../net/link.dart';
import '../../net/models.dart';
import '../../net/rpc.dart';
import '../../state/chat.dart';
import '../../state/store.dart';
import 'attachments.dart';

/// Waits for the files and then sends, into the chat it was written in and no other, whether that
/// is still open or not. The message box of that chat takes it over when it is opened again.
class HeldSend {
  HeldSend(
    this.store,
    this._link,
    this.sid,
    this.files, {
    required this.text,
    required this.isInterrupt,
  });
  final Store store;
  final Requester _link;
  final String sid;
  final DraftFiles files;

  /// The words, as they were when the box was left.
  String text;

  /// It stops the turn that runs.
  final bool isInterrupt;

  /// The box it was written in, while that is there: it does the sending then.
  void Function()? onSettled;

  /// False once a file did not go up: the message waits for its box, unsent.
  bool isWaiting = true;
  bool _isTakenBack = false;

  static final _all = <String, HeldSend>{};

  /// What waits in the chat [sid] of [store]. A box that asks takes it over.
  static HeldSend? take(Store store, String sid) {
    final it = _all[sid];
    if (it == null || !identical(it.store, store)) return null;
    if (!it.isWaiting) _all.remove(sid);
    return it;
  }

  Future<void> start() async {
    _all[sid] = this;
    await files.settled();
    if (_isTakenBack) return;
    isWaiting = false;
    final box = onSettled;
    if (box != null) {
      _drop();
      return box();
    }
    final sent = [...files.files];
    if (sent.any((f) => f.state != UploadState.ready)) return;
    _drop();
    files.dispose();
    ChatController.saveDraft(sid, '').ignore();
    sendWithFiles(
      store,
      _link,
      sid,
      text,
      how: how(store, sid, text, isInterrupt: isInterrupt),
      sent: sent,
    ).ignore();
  }

  /// It is a draft again, as it was before.
  void takeBack() {
    _isTakenBack = true;
    _drop();
  }

  void _drop() {
    if (identical(_all[sid], this)) _all.remove(sid);
  }

  /// How a message goes to a chat that works or rests now.
  static PromptHow how(
    Store store,
    String sid,
    String text, {
    required bool isInterrupt,
  }) => isInterrupt
      ? PromptHow.interruptThenSend
      : text.startsWith('/') ||
            store.sessions[sid]?.status != SessionStatus.working
      ? PromptHow.queue
      : PromptHow.steer;
}
