import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/services/settings/mobile_settings_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/settings/settings.dart';
import 'package:pinepods_mobile/ui/themes.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  late MobileSettingsService service;
  late SettingsBloc bloc;

  setUp(() async {
    TestWidgetsFlutterBinding.ensureInitialized();
    SharedPreferences.setMockInitialValues({});
    service = (await MobileSettingsService.instance())!;
    service
      ..theme = 'Dracula'
      ..matchSystemTheme = false
      ..lightTheme = null
      ..darkTheme = null;
    bloc = SettingsBloc(service);
  });

  test('one fixed theme is the default', () {
    expect(bloc.currentSettings.matchSystemTheme, isFalse);
    expect(bloc.currentSettings.theme, 'Dracula');
  });

  test('turning it on settles both themes and keeps the fixed one', () {
    bloc.setMatchSystemTheme(true);
    expect((service.matchSystemTheme, service.lightTheme, service.darkTheme), (true, 'Nordic Light', 'Dracula'));
    bloc.setLightTheme('Paper Cream');
    bloc.setMatchSystemTheme(false);
    bloc.setMatchSystemTheme(true);
    expect(service.lightTheme, 'Paper Cream');
    expect(service.theme, 'Dracula');
  });

  test('takes over the choice made on another device', () {
    bloc.applyServerTheme(ServerThemeSettings.fromJson(
        {'theme': 'nordic', 'match_system': true, 'light_theme': 'Light', 'dark_theme': 'My web theme'}));
    expect(bloc.currentSettings.theme, 'Nordic');
    expect(bloc.currentSettings.matchSystemTheme, isTrue);
    expect(service.darkTheme, 'My web theme');
    expect(ThemeRegistry.darkKey(bloc.currentSettings), 'Nordic');
  });

  test('a server that only knows one theme leaves this device matching', () {
    bloc.setMatchSystemTheme(true);
    bloc.applyServerTheme(ServerThemeSettings.fromJson({'theme': 'Neon'}));
    expect(bloc.currentSettings.theme, 'Neon');
    expect(bloc.currentSettings.matchSystemTheme, isTrue);
    expect(bloc.currentSettings.darkTheme, 'Dracula');
  });

  testWidgets('the light picker offers light themes only, plus the selected one', (tester) async {
    Future<void> show(String selected) => tester.pumpWidget(MaterialApp(
          home: Scaffold(
            body: ThemePicker(
              label: 'Light theme',
              icon: PhosphorIconsRegular.sun,
              selected: selected,
              dark: false,
              onChanged: (_) {},
            ),
          ),
        ));
    List<String?> offered() => tester
        .widget<DropdownButton<String>>(find.byType(DropdownButton<String>))
        .items!
        .map((item) => item.value)
        .toList();

    await show('Light');
    expect(offered(), isNot(contains('Dracula')));
    expect(offered(), contains('Paper Cream'));
    await show('Dracula');
    expect(offered(), contains('Dracula'));
  });
}
