/// The app talks to the box it is paired with and to no one else: an answer that leads on to
/// another address is a failure, never a second call.
library;

import 'dart:io';

/// What `WebSocket.connect` asks of a client, without following redirects.
class Dialer implements HttpClient {
  Dialer([HttpClient? client]) : _client = client ?? HttpClient();
  final HttpClient _client;

  @override
  Future<HttpClientRequest> openUrl(String method, Uri url) async =>
      (await _client.openUrl(method, url))..followRedirects = false;

  @override
  void close({bool force = false}) => _client.close(force: force);

  @override
  dynamic noSuchMethod(Invocation invocation) => throw UnsupportedError(
    'the dialer only opens the line: ${invocation.memberName}',
  );
}
