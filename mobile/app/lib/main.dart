import 'dart:io';

import 'package:flutter/widgets.dart';
import 'package:path_provider/path_provider.dart';

import 'state/prefs.dart';
import 'ui/app.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  final prefs = await Prefs.load();
  Directory? notes;
  try {
    notes = Directory('${(await getApplicationSupportDirectory()).path}/notes');
  } catch (e) {
    // a note then says that the phone does not keep it
    debugPrint('femme notes: no place on the phone: $e');
  }
  runApp(FemmeApp(prefs: prefs, notesDir: notes));
}
