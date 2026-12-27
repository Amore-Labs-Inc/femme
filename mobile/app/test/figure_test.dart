import 'dart:ui' as ui;

import 'package:femme_mobile/ui/home/figure.dart';
import 'package:flutter/cupertino.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  testWidgets('each figure is listed with the rows its picture has', (t) async {
    final sizes = await t.runAsync(() async {
      final out = <String, (int, int)>{};
      for (final look in drawnFigures.keys) {
        final data = await rootBundle.load('assets/figures/$look.png');
        final codec = await ui.instantiateImageCodec(data.buffer.asUint8List());
        final image = (await codec.getNextFrame()).image;
        out[look] = (image.width, image.height);
      }
      return out;
    });
    for (final MapEntry(key: look, value: rows) in drawnFigures.entries) {
      expect(sizes![look], (32, rows), reason: look);
    }
  });

  testWidgets('every picture among the figures is listed', (t) async {
    // a head that is drawn but not listed would be shown as the plain one
    final files = await t.runAsync(() async {
      final all = await AssetManifest.loadFromAssetBundle(rootBundle);
      return {
        for (final a in all.listAssets())
          if (a.startsWith('assets/figures/') && a.endsWith('.png'))
            a.substring('assets/figures/'.length, a.length - 4),
      };
    });
    expect(files, drawnFigures.keys.toSet());
    expect(files, contains('desk-neon'));
    expect(files, contains('desk-opus'), reason: 'an older box still says it');
  });

  testWidgets('a figure is as high as it is drawn, wherever it is asked', (
    t,
  ) async {
    await t.pumpWidget(
      const Directionality(
        textDirection: TextDirection.ltr,
        child: Center(child: Figure(look: 'desk-opus')),
      ),
    );
    final box = t.renderObject<RenderBox>(find.byType(Figure));
    // 40 asked: 32 pixels across at 4 to 3 on this screen, 29 rows of them
    expect(box.size.width, closeTo(42.67, 0.01));
    expect(box.size.height, closeTo(42.67 * 29 / 32, 0.01));
    // the home's middle asks how high its content is at the page's full width
    expect(box.getMaxIntrinsicHeight(345), box.size.height);
    expect(box.getMinIntrinsicHeight(345), box.size.height);
  });
}
