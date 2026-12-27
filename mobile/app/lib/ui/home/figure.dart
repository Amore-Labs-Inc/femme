import 'package:flutter/cupertino.dart';

/// The looks that have a picture (`assets/figures/<look>.png`, see its README), each with how
/// many rows of pixels it has; every one is 32 across. The height is said here and not left to
/// the picture: a picture asked how high it would be in a wide place answers for that whole
/// width, and a list that asks (the home's middle) then lays out far more room than it takes.
const drawnFigures = <String, int>{
  'academy-fable': 34,
  'accountant-qwen': 31,
  'cola-opus': 34,
  'desk-neon': 31,
  'desk-opus': 29,
  'exposure-astra': 33,
  'femme-astra': 28,
  'femme-opus': 27,
  'inference-deepseek': 30,
  'inference-neon': 30,
};

/// A manager's small pixel head, about [size] across, standing still. Pixel art must fall on
/// whole screen pixels to stay sharp, so the real width is the nearest size that does. A look
/// without a picture is a plain head in the seat's own [color].
class Figure extends StatelessWidget {
  const Figure({super.key, this.look, this.color, this.size = 40});
  final String? look;

  /// `0xAARRGGBB`.
  final int? color;
  final double size;

  @override
  Widget build(BuildContext context) {
    final dpr = MediaQuery.devicePixelRatioOf(context);
    final per = (size * dpr / 32).round().clamp(1, 64);
    final wide = 32 * per / dpr;
    final rows = drawnFigures[look];
    return ExcludeSemantics(
      child: rows != null
          ? SizedBox(
              width: wide,
              height: rows * per / dpr,
              child: Image.asset(
                'assets/figures/$look.png',
                fit: BoxFit.fill,
                filterQuality: FilterQuality.none,
              ),
            )
          : CustomPaint(
              size: Size.square(wide),
              painter: _PlainHead(Color(color ?? 0xFF9A9A96)),
            ),
    );
  }
}

class _PlainHead extends CustomPainter {
  const _PlainHead(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final u = size.width / 32;
    const ink = Color(0xFF1E1E1E);
    final p = Paint()..isAntiAlias = false;
    void rect(double x, double y, double w, double h, Color c) => canvas
        .drawRect(Rect.fromLTWH(x * u, y * u, w * u, h * u), p..color = c);
    // a body with an outline, two eyes, four feet: the cast's shape
    rect(4, 5, 24, 22, ink);
    rect(5, 6, 22, 20, color);
    rect(10, 13, 3, 6, ink);
    rect(19, 13, 3, 6, ink);
    rect(10, 13, 1, 2, const Color(0xFFFFFFFF));
    rect(19, 13, 1, 2, const Color(0xFFFFFFFF));
    for (final x in const [7.0, 12.0, 17.0, 22.0]) {
      rect(x, 27, 4, 4, ink);
      rect(x + 1, 26, 2, 4, color);
    }
  }

  @override
  bool shouldRepaint(_PlainHead old) => old.color != color;
}
