import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/ui/themes.dart';

void main() {
  group('ThemeRegistry.normalizeKey', () {
    test('keeps exact keys', () {
      expect(ThemeRegistry.normalizeKey('Nordic Light'), 'Nordic Light');
    });

    test('matches server names regardless of case', () {
      expect(ThemeRegistry.normalizeKey('light'), 'Light');
      expect(ThemeRegistry.normalizeKey('NORDIC'), 'Nordic');
    });

    test('falls back to Dark for unknown names', () {
      expect(ThemeRegistry.normalizeKey('My Custom Theme'), 'Dark');
    });

    test('always yields exactly one dropdown item', () {
      for (final stored in ['light', 'Dark', 'My Custom Theme']) {
        final key = ThemeRegistry.normalizeKey(stored);
        expect(ThemeRegistry.themeList.where((t) => t.key == key).length, 1);
      }
    });
  });

  double contrast(Color a, Color b) {
    final la = a.computeLuminance(), lb = b.computeLuminance();
    return (la > lb ? la + 0.05 : lb + 0.05) / (la > lb ? lb + 0.05 : la + 0.05);
  }

  group('every theme', () {
    for (final theme in ThemeRegistry.themeList) {
      final data = ThemeRegistry.getThemeData(theme.key);

      test('${theme.key} is classified by its background', () {
        expect(theme.isDark, isDarkColor(data.scaffoldBackgroundColor));
      });

      test('${theme.key} has system bar icons that stand out', () {
        final overlay = data.appBarTheme.systemOverlayStyle!;
        final bar = data.appBarTheme.backgroundColor!;
        Color icons(Brightness brightness) => brightness == Brightness.light ? Colors.white : Colors.black;
        expect(contrast(icons(overlay.statusBarIconBrightness!), bar), greaterThanOrEqualTo(4.5));
        // iOS is told the bar's brightness, not the icons'.
        expect(overlay.statusBarBrightness, isNot(overlay.statusBarIconBrightness));
        expect(
          contrast(icons(overlay.systemNavigationBarIconBrightness!), overlay.systemNavigationBarColor!),
          greaterThanOrEqualTo(4.5),
        );
      });

      test('${theme.key} shows finished episodes clearly', () {
        final card = data.cardTheme.color ?? data.cardColor;
        expect(contrast(completedColor(data), card), greaterThanOrEqualTo(3.0));
      });
    }
  });

  group('matching the system', () {
    AppSettings settings({String theme = 'Dracula', String? light, String? dark}) =>
        AppSettings.sensibleDefaults().copyWith(theme: theme, lightTheme: light, darkTheme: dark);

    test('uses the chosen themes', () {
      final s = settings(light: 'Paper Cream', dark: 'Abyss');
      expect(ThemeRegistry.lightKey(s), 'Paper Cream');
      expect(ThemeRegistry.darkKey(s), 'Abyss');
    });

    test('starts from the fixed theme', () {
      expect(ThemeRegistry.lightKey(settings()), 'Nordic Light');
      expect(ThemeRegistry.darkKey(settings()), 'Dracula');
      expect(ThemeRegistry.lightKey(settings(theme: 'Minty Fresh')), 'Minty Fresh');
      expect(ThemeRegistry.darkKey(settings(theme: 'Minty Fresh')), 'Nordic');
    });

    test('a web custom theme falls back to one of the right kind', () {
      final s = settings(light: 'My Custom Theme', dark: 'My Custom Theme');
      expect(ThemeRegistry.getTheme(ThemeRegistry.lightKey(s)).isDark, isFalse);
      expect(ThemeRegistry.getTheme(ThemeRegistry.darkKey(s)).isDark, isTrue);
    });
  });
}
