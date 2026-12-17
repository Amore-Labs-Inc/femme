import 'package:femme_mobile/net/rpc.dart';
import 'package:femme_mobile/state/apps.dart';
import 'package:flutter_test/flutter_test.dart';

import 'apps_fixture.dart';

void main() {
  test('the list is read; an entry without an id is dropped', () {
    final l = parseApps(appsBody);
    expect(l.apps.map((a) => a.id), [
      'shop',
      'survey',
      'mail',
      'old-bot',
      'metrics',
      'gpu-1',
    ]);
    expect(l.problems, ['hostb: could not be reached']);
    expect(l.at, DateTime.utc(2026, 12, 17, 15, 12, 51));
    final shop = l.apps.first;
    expect(shop.org, 'Acme');
    expect(shop.domains.length, 2);
    expect(shop.envVars, 3);
    expect(shop.inUse, isTrue);
    expect(shop.adminCli, isFalse);
    expect(shop.detailed, isFalse);
    expect(shop.hasEnv, isTrue);
    expect(l.apps[4].hasEnv, isFalse);
    expect(() => parseApps('{"error":"x"}'), throwsFormatException);
    expect(() => parseApps('[]'), throwsFormatException);
  });

  test('the count is the apps in use and how many of them have a problem', () {
    final apps = parseApps(appsBody).apps;
    // gpu-1 is down but not in use: it does not count
    expect(appsCount(apps), (inUse: 4, bad: 1));
    expect(appsCountText(apps), '4 · 1▲');
    expect(appsCountSpoken(apps), '4 in use, 1 with a problem');
    final fine = apps.where((a) => a.status == 'up').toList();
    expect(appsCountText(fine), '3');
    expect(appsCountSpoken(fine), '3 in use');
  });

  test('sections: organisations first, then where the rest runs', () {
    final g = groupApps(parseApps(appsBody).apps);
    expect(g.map((x) => x.title), [
      'Acme',
      'hosta · Dokploy',
      'boxa · services',
      'AWS machines',
    ]);
    expect(g[0].apps.map((a) => a.id), ['shop', 'survey']);
    expect(g[1].apps.map((a) => a.id), ['mail', 'old-bot']);
    expect(appGroupTitle(const AppInfo(id: 'x')), 'Other');
    expect(appGroupTitle(const AppInfo(id: 'x', source: 'docker')), 'Docker');
    expect(
      appGroupTitle(const AppInfo(id: 'x', source: 'k8s', where: 'h')),
      'h · k8s',
    );
  });

  test('status words and levels', () {
    expect(appStatusWord(''), 'unknown');
    expect(appStatusWord('stopped'), 'stopped');
    expect(appLevel('up'), AppLevel.ok);
    expect(appLevel('unreachable'), AppLevel.bad);
    expect(appLevel('error'), AppLevel.bad);
    expect(appLevel('stopped'), AppLevel.idle);
    expect(appLevel('deploying'), AppLevel.busy);
    expect(appLevel('new-word'), AppLevel.unknown);
  });

  test('one app: actions, admin command, notes and how it is deleted', () {
    final a = parseApp(appBody);
    expect(a.detailed, isTrue);
    expect(a.actions, ['deploy', 'restart', 'stop']);
    expect(a.adminCommand, '');
    expect(a.notes, 'Ask before a deploy on Fridays.');
    expect(a.github, 'acme/shop');
    expect(a.envNames.length, 3);
    final d = a.delete!;
    expect(d.sentence, 'delete shop and its domains for good');
    expect(d.what.length, 3);
    expect(d.volumes, isTrue);
    expect(
      parseApp('{"id":"m","admin_cli":true,"admin":{"cli":"mail-cli"}}')
          .adminCommand,
      'mail-cli',
    );
    // no delete, or one that cannot be confirmed: not offered
    expect(parseApp('{"id":"m","delete":null}').delete, isNull);
    expect(parseApp('{"id":"m","delete":{"what":["x"]}}').delete, isNull);
    expect(() => parseApp('{"error":"no such app"}'), throwsFormatException);
  });

  test('the deploy line', () {
    final now = DateTime.utc(2026, 12, 17, 15);
    final a = parseApp(appBody);
    expect(deployLine(a, now), 'deployed 1 d ago');
    expect(deployLine(const AppInfo(id: 'x'), now), isNull);
    expect(
      deployLine(const AppInfo(id: 'x', deployState: 'running'), now),
      'deploying…',
    );
    expect(
      deployLine(
        AppInfo(
          id: 'x',
          deployState: 'error',
          lastDeploy: now.subtract(const Duration(minutes: 5)),
        ),
        now,
      ),
      'last deploy failed · 5 min ago',
    );
    expect(agoWords(now.subtract(const Duration(hours: 3)), now), '3 h');
    expect(agoWords(now, now), 'moments');
  });

  test('actions: labels, which ones ask first, what an action answered', () {
    expect(
      ['deploy', 'redeploy', 'restart', 'stop', 'start'].map(actionLabel),
      ['Deploy', 'Redeploy', 'Restart', 'Stop', 'Start'],
    );
    expect(actionLabel('rebuild'), 'Rebuild');
    expect(actionConfirms('stop'), isTrue);
    expect(actionConfirms('deploy'), isTrue);
    expect(actionConfirms('redeploy'), isTrue);
    expect(actionConfirms('restart'), isFalse);
    expect(actionConfirms('start'), isFalse);
    final q = actionQuestion(parseApp(appBody), 'stop');
    expect(q.title, 'Stop shop?');
    expect(q.message, contains('stops answering'));
    expect(parseDone('{"done":"restarted shop"}'), 'restarted shop');
    expect(parseDone('nonsense'), '');
  });

  test('the delete sentence has to be typed letter for letter', () {
    const s = 'delete shop and its domains for good';
    expect(deleteTyped(s, s), isTrue);
    expect(deleteTyped('$s ', s), isTrue, reason: 'a keyboard leaves a space');
    expect(deleteTyped('Delete shop and its domains for good', s), isFalse);
    expect(deleteTyped('delete shop', s), isFalse);
    expect(deleteTyped('', s), isFalse);
    expect(deleteTyped('', ''), isFalse);
  });

  test('events come newest first, with words for their kinds', () {
    final e = parseAppEvents(eventsBody);
    expect(e.map((x) => x.rev), [183, 182, 181]);
    expect(eventWord(e.first.kind), 'deploy failed');
    expect(e.first.detail, 'build exited 1');
    expect(eventLevel('deploy_failed'), AppLevel.bad);
    expect(eventLevel('deployed'), AppLevel.ok);
    expect(eventLevel('secret_revealed'), AppLevel.unknown);
    expect(() => parseAppEvents('{}'), throwsFormatException);
  });

  test('logs', () {
    expect(
      parseAppLogs('{"lines":"a\\nb [DATABASE_URL]"}'),
      'a\nb [DATABASE_URL]',
    );
    expect(() => parseAppLogs('{"error":"x"}'), throwsFormatException);
  });

  test(
    'the environment: plain values kept, a secret never, states in words',
    () {
      final env = parseAppEnv(envBody);
      expect(env.imported, isTrue);
      expect(env.vars.map((v) => v.name), ['DATABASE_URL', 'NODE_ENV', 'PORT']);
      expect(env.vars[0].secret, isTrue);
      expect(env.vars[0].value, isNull);
      expect(env.vars[0].len, 96);
      expect(env.vars[1].value, 'production');
      expect(env.vars[1].hasPrev, isTrue);
      expect(envStateWord(env.vars[0].state), 'conflict');
      expect(envStateWord(env.vars[1].state), isNull);
      expect(envStateWord(env.vars[2].state), 'to push');
      expect(envConflicts(env), 1);
      expect(envHeader(env), '3 variables · conflict: 1 · to push: 1');
      expect(envHeader(const AppEnv(vars: [EnvVar(name: 'A')])), '1 variable');
      // an answer that wrongly carried a secret's value: it is not kept
      final leaky = parseAppEnv(
        '{"vars":[{"name":"K","secret":true,"value":"s3cret"}]}',
      );
      expect(leaky.vars.single.value, isNull);
      expect(parseAppEnv('{"imported":false,"vars":[]}').imported, isFalse);
      expect(() => parseAppEnv('{"error":"x"}'), throwsFormatException);
    },
  );

  test('variable names and what a change did', () {
    expect(validEnvName('DATABASE_URL'), isTrue);
    expect(validEnvName('_x1'), isTrue);
    expect(validEnvName('1X'), isFalse);
    expect(validEnvName('A B'), isFalse);
    expect(validEnvName(''), isFalse);
    expect(
      envApplied('{"written":["X"],"applied":"restart"}'),
      contains('restarted'),
    );
    expect(
      envApplied('{"written":["X"],"applied":"redeploy"}'),
      contains('deployed'),
    );
    expect(envApplied('{"written":["X"],"applied":null}'), isNull);
  });

  test('a reveal: the value, and an error that never quotes the answer', () {
    expect(parseRevealed('{"value":"s3cret"}'), 's3cret');
    for (final bad in ['{"valu":"s3cret-A"}', 's3cret-A', '{"value":7}']) {
      try {
        parseRevealed(bad);
        fail('no error for $bad');
      } on FormatException catch (e) {
        expect('$e', isNot(contains('s3cret')));
        expect(describeAppsError(e), isNot(contains('s3cret')));
      }
    }
  });

  test('errors: an old box says update it, anything else its own words', () {
    const old = 'the box is too old for apps: update it';
    expect(describeAppsError(const FemmeError('Unsupported', '')), old);
    expect(
      describeAppsError(
        const FemmeError(
          'Bad',
          'path must be under /api/accounts, /api/keys or /api/meta',
        ),
      ),
      old,
    );
    expect(describeAppsError(const FemmeError('Http404', 'HTTP 404')), old);
    expect(
      describeAppsError(const FemmeError('Http404', 'shop: no such app')),
      'shop: no such app',
    );
    expect(
      describeAppsError(const FemmeError('Http400', 'not a Dokploy app')),
      'not a Dokploy app',
    );
    expect(
      describeAppsError(const FormatException('no apps in the answer')),
      'bad answer from the box: no apps in the answer',
    );
  });

  test('paths are escaped', () {
    expect(appPath('shop'), '/api/apps/shop');
    expect(appPath('shop', '/logs?tail=200'), '/api/apps/shop/logs?tail=200');
    expect(
      appEnvPath('shop', 'A_B', '/reveal'),
      '/api/apps/shop/env/A_B/reveal',
    );
    expect(vaultRevealPath('GROQ_KEY'), '/api/apps/vault/GROQ_KEY/reveal');
    expect(appPath('a b'), '/api/apps/a%20b');
  });
}
