import '../net/link.dart';
import '../net/rpc.dart';

/// Tells the box that [feature] (a few plain words, no user content: `dark mode: on`,
/// `files screen`) was used, for what only the app knows of; the box counts the requests it gets
/// by itself (`femmed usage`). Fire and forget: nothing waits for it, nothing is shown, and a
/// refusal (an older box), a timeout or no connection is dropped. Offline it does nothing.
void used(Requester link, String feature) {
  if (!link.isOnline) return;
  try {
    final req = Req.boardApi('POST', '/api/usage', body: feature);
    const timeout = Duration(seconds: 10);
    // `track: false`: an older box's refusal must not show as the link's last failed request.
    final sent = link is Link
        ? link.req(req, timeout: timeout, resend: false, track: false)
        : link.req(req, timeout: timeout, resend: false);
    sent.ignore();
  } catch (_) {
    // A count is never worth an error.
  }
}
