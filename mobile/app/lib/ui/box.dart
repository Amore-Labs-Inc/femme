import 'package:flutter/cupertino.dart';

import 'box/accounts.dart';
import 'box/apps.dart';
import 'box/info.dart';
import 'box/issues.dart';
import 'box/keys.dart';
import 'box/providers.dart';
import 'box/prs.dart';
import 'box/subscriptions.dart';
import 'box/throughput.dart';
import 'femme.dart';
import 'widgets.dart';

/// The machine: what femmed runs, the PRs waiting, the Claude accounts, the API keys, the key
/// vault, the apps, the subscriptions, the model providers, the issues.
class BoxTab extends StatelessWidget {
  const BoxTab({super.key});

  @override
  Widget build(BuildContext context) {
    final link = Femme.of(context).link.state.value;
    return TabPage(
      title: 'Box',
      status: linkLine(link),
      dot: linkColor(link),
      slivers: const [
        SliverToBoxAdapter(child: BoxInfoSection()),
        SliverToBoxAdapter(child: PrsSection()),
        SliverToBoxAdapter(child: AccountsSection()),
        SliverToBoxAdapter(child: KeysSection()),
        SliverToBoxAdapter(child: VaultKeysSection()),
        SliverToBoxAdapter(child: AppsSection()),
        SliverToBoxAdapter(child: SubscriptionsSection()),
        SliverToBoxAdapter(child: ThroughputSection()),
        SliverToBoxAdapter(child: ProvidersSection()),
        SliverToBoxAdapter(child: IssuesSection()),
      ],
    );
  }
}
