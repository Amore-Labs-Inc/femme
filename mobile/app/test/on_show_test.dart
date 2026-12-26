import 'package:femme_mobile/net/link.dart';
import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/on_show.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter_test/flutter_test.dart';

class _Box extends Link {
  _Box() : super(clientInstance: 1);
  final said = <Object?>[];
  bool on = true;

  @override
  bool get isOnline => on;

  void turn(bool online) {
    on = online;
    state.value = LinkState(online ? LinkPhase.online : LinkPhase.offline);
  }

  @override
  Future<Resp> req(
    Object req, {
    String? op,
    Duration? timeout,
    bool resend = true,
    bool track = true,
  }) async {
    said.add(((req as Map)['BoardApi'] as Map)['body']);
    return const Resp('BoardApi', {'status': 200, 'body': '{}'});
  }
}

const _a = '{"sid":"a","front":true}', _b = '{"sid":"b","front":true}';
const _none = '{"sid":null,"front":true}';

void main() {
  test('the box hears which chat is open, on each new connection', () {
    final box = _Box()..turn(true);
    final chat = OnShow(box, 'a')..visible(true);
    expect(box.said, [_a]);
    box.turn(false);
    box.turn(true);
    expect(box.said, [_a, _a]);
    chat.dispose();
    expect(box.said, [_a, _a, _none]);
    box.turn(false);
    box.turn(true);
    expect(box.said.length, 3, reason: 'a closed chat says nothing');
  });

  test('a chat that closes under another one does not take it away', () {
    final box = _Box()..turn(true);
    final a = OnShow(box, 'a')..visible(true);
    final b = OnShow(box, 'b')..visible(true);
    a.dispose();
    expect(box.said, [_a, _b]);
    b.dispose();
    expect(box.said.last, _none);
  });

  test('a chat behind another tab is not on the screen', () {
    final box = _Box()..turn(true);
    final chat = OnShow(box, 'a')..visible(true);
    chat.visible(false);
    expect(box.said, [_a, _none]);
    box.turn(false);
    box.turn(true);
    expect(box.said.length, 2, reason: 'still behind it');
    chat.visible(true);
    expect(box.said.last, _a);
    chat.dispose();
  });

  testWidgets('tabs and pages over a chat hide it, and closing them shows it', (
    t,
  ) async {
    final box = _Box()..turn(true);
    final tabs = CupertinoTabController();
    addTearDown(tabs.dispose);
    await t.pumpWidget(
      CupertinoApp(
        home: CupertinoTabScaffold(
          controller: tabs,
          tabBar: CupertinoTabBar(
            items: const [
              BottomNavigationBarItem(icon: Icon(CupertinoIcons.chat_bubble)),
              BottomNavigationBarItem(icon: Icon(CupertinoIcons.gear)),
            ],
          ),
          tabBuilder: (_, i) => CupertinoTabView(
            builder: (_) => i == 0 ? _Page(box, 'a') : const Text('other'),
          ),
        ),
      ),
    );
    expect(box.said, [_a]);
    tabs.index = 1;
    await t.pumpAndSettle();
    expect(box.said.last, _none);
    tabs.index = 0;
    await t.pumpAndSettle();
    expect(box.said.last, _a);
    final nav = Navigator.of(t.element(find.text('a')));
    nav.push(CupertinoPageRoute<void>(builder: (_) => _Page(box, 'b')));
    await t.pumpAndSettle();
    expect(box.said.last, _b);
    nav.pop();
    await t.pumpAndSettle();
    expect(box.said.last, _a);
  });
}

/// Says it as the chat's page does.
class _Page extends StatefulWidget {
  const _Page(this.box, this.sid);
  final _Box box;
  final String sid;

  @override
  State<_Page> createState() => _PageState();
}

class _PageState extends State<_Page> {
  late final _onShow = OnShow(widget.box, widget.sid);

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _onShow.visible(TickerMode.valuesOf(context).enabled);
  }

  @override
  void dispose() {
    _onShow.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Text(widget.sid);
}
