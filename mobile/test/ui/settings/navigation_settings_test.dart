// Choosing the bottom bar's pages and the page behind the top bar's button.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/bloc/ui/pager_bloc.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/settings/mobile_settings_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/app_pages.dart';
import 'package:pinepods_mobile/ui/settings/navigation_settings.dart';
import 'package:pinepods_mobile/ui/themes.dart';
import 'package:pinepods_mobile/ui/widgets/pinepods_bottom_nav.dart';
import 'package:provider/provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  late SettingsBloc settings;
  late PagerBloc pager;
  late MobileSettingsService service;

  setUp(() async {
    SharedPreferences.setMockInitialValues({});
    service = (await MobileSettingsService.instance())!;
  });

  /// The bars as the app has them, with a way into the settings.
  Future<void> pump(WidgetTester tester) async {
    tester.view.physicalSize = const Size(420, 1600);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    // The service outlives a test, and so do its preferences.
    service
      ..bottomBarOrder = defaultBottomBarOrder
      ..bottomBarHidden = defaultBottomBarHidden
      ..topBarShortcut = defaultTopBarShortcut
      ..returnToFirstTabMinutes = 0;
    settings = SettingsBloc(service);
    pager = PagerBloc();
    await tester.pumpWidget(MultiProvider(
      providers: [Provider<SettingsBloc>.value(value: settings), Provider<PagerBloc>.value(value: pager)],
      child: MaterialApp(
        theme: Themes.lightTheme().themeData,
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: Builder(
          builder: (context) => Scaffold(
            appBar: AppBar(actions: const [TopBarShortcut()]),
            body: TextButton(
              onPressed: () => Navigator.push(context, MaterialPageRoute<void>(builder: (_) => const NavigationSettings())),
              child: const Text('open'),
            ),
            bottomNavigationBar: StreamBuilder<int>(
              stream: pager.currentPage,
              initialData: 0,
              builder: (context, page) => StreamBuilder<AppSettings>(
                stream: settings.settings,
                builder: (context, _) => PinepodsBottomNav(
                  order: settings.currentSettings.bottomBarPages,
                  selectedIndex: page.data!,
                  onSelect: pager.changePage,
                ),
              ),
            ),
          ),
        ),
      ),
    ));
    await tester.pumpAndSettle();
  }

  Future<void> open(WidgetTester tester) async {
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
  }

  Future<void> save(WidgetTester tester) async {
    await tester.tap(find.text('Save'));
    await tester.pumpAndSettle(const Duration(seconds: 2));
  }

  Finder toggle(String page) => find.descendant(of: find.byKey(Key(page)), matching: find.byType(Switch));
  Finder inBar(String text) => find.descendant(of: find.byType(PinepodsBottomNav), matching: find.text(text));

  testWidgets('the queue is behind the top button and not a tab until it is chosen', (tester) async {
    await pump(tester);
    expect(settings.currentSettings.bottomBarPages, isNot(contains('Queue')));
    expect(find.byTooltip('Queue'), findsOneWidget);
    expect(find.byIcon(PhosphorIconsRegular.queue), findsOneWidget);
    expect(inBar('Feed'), findsOneWidget);

    await open(tester);
    expect(tester.widget<Switch>(toggle('Queue')).value, isFalse);
    await tester.tap(toggle('Queue'));
    await tester.tap(toggle('Feed'));
    await tester.pumpAndSettle();
    await save(tester);

    expect(inBar('Queue'), findsOneWidget);
    expect(inBar('Feed'), findsNothing);
    expect(settings.currentSettings.bottomBarPages.take(3), ['Home', 'Inbox', 'Queue']);
  });

  testWidgets('the choice is there after a restart', (tester) async {
    await pump(tester);
    await open(tester);
    await tester.tap(toggle('People'));
    await tester.pumpAndSettle();
    await save(tester);
    final again = SettingsBloc(service).currentSettings;
    expect(again.bottomBarHidden, containsAll(['Queue', 'People']));
    expect(again.bottomBarPages, isNot(contains('People')));
  });

  testWidgets('the open tab stays open when others before it go', (tester) async {
    await pump(tester);
    pager.changePage(2);
    await tester.pumpAndSettle();
    expect(settings.currentSettings.bottomBarPages[2], 'Inbox');

    await open(tester);
    await tester.tap(toggle('Feed'));
    await tester.pumpAndSettle();
    await save(tester);
    expect(settings.currentSettings.bottomBarPages[pager.page.value], 'Inbox');

    await open(tester);
    await tester.tap(toggle('Inbox'));
    await tester.pumpAndSettle();
    await save(tester);
    expect(pager.page.value, 0, reason: 'its own tab is gone');
  });

  testWidgets('the last tab cannot be turned off', (tester) async {
    await pump(tester);
    await open(tester);
    for (final page in defaultBottomBarOrder.where((p) => p != 'Home' && p != 'Queue')) {
      await tester.tap(toggle(page));
      await tester.pumpAndSettle();
    }
    expect(tester.widget<Switch>(toggle('Home')).onChanged, isNull);
    await save(tester);
    expect(settings.currentSettings.bottomBarPages, ['Home']);
    expect(inBar('Home'), findsOneWidget);
  });

  testWidgets('any page can take the place of the queue button', (tester) async {
    await pump(tester);
    await open(tester);
    await tester.tap(find.text('Top bar button'));
    await tester.pumpAndSettle();
    expect(find.text('Ask your library'), findsNothing, reason: 'this server cannot answer questions');
    await tester.tap(find.widgetWithText(ListTile, 'Stats').last);
    await tester.pumpAndSettle();
    await save(tester);
    expect(find.byTooltip('Stats'), findsOneWidget);
    expect(find.byIcon(PhosphorIconsRegular.chartBar), findsOneWidget);
    expect(find.byTooltip('Queue'), findsNothing);
  });

  testWidgets('the button goes to the tab of a page that has one', (tester) async {
    await pump(tester);
    settings.setTopBarShortcut('Podcasts');
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Podcasts'));
    await tester.pumpAndSettle();
    expect(settings.currentSettings.bottomBarPages[pager.page.value], 'Podcasts');
  });

  testWidgets('the time before going back to the first tab is saved with the page', (tester) async {
    Future<void> choose(String time) async {
      await tester.tap(find.text('Return to the first tab'));
      await tester.pumpAndSettle();
      await tester.tap(find.widgetWithText(ListTile, time).last);
      await tester.pumpAndSettle();
    }

    await pump(tester);
    await open(tester);
    expect(find.text('Never'), findsOneWidget);
    await choose('1 hour');
    expect(find.text('1 hour'), findsOneWidget);

    // Leaving without saving drops it, like the rest of the page.
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(settings.currentSettings.returnToFirstTabMinutes, 0);

    await open(tester);
    await choose('30 minutes');
    await save(tester);
    expect(settings.currentSettings.returnToFirstTabMinutes, 30);
    expect(SettingsBloc(service).currentSettings.returnToFirstTabMinutes, 30);

    await open(tester);
    await tester.tap(find.text('Reset to Default'));
    await tester.pumpAndSettle();
    await save(tester);
    expect(settings.currentSettings.returnToFirstTabMinutes, 0);
  });

  testWidgets('reset brings the defaults back', (tester) async {
    await pump(tester);
    settings.setBottomBar(['Queue', ...defaultBottomBarOrder.where((p) => p != 'Queue')], ['Home']);
    settings.setTopBarShortcut('Settings');
    await tester.pumpAndSettle();
    await open(tester);
    await tester.tap(find.text('Reset to Default'));
    await tester.pumpAndSettle();
    await save(tester);
    expect(settings.currentSettings.bottomBarOrder, defaultBottomBarOrder);
    expect(settings.currentSettings.bottomBarHidden, defaultBottomBarHidden);
    expect(settings.currentSettings.topBarShortcut, defaultTopBarShortcut);
  });

  test('every page has its own icon', () {
    final icons = {for (final page in topBarShortcutPages) bottomNavIcon(page).codePoint};
    expect(icons, hasLength(topBarShortcutPages.length));
  });
}
