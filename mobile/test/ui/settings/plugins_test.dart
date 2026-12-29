// The plugins page: what's listed, the form drawn from a plugin's settings, and revoking.

import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/server_features.dart';
import 'package:pinepods_mobile/services/plugins/plugin_service.dart';
import 'package:pinepods_mobile/ui/settings/plugins.dart';
// ignore: depend_on_referenced_packages
import 'package:plugin_platform_interface/plugin_platform_interface.dart';
// ignore: depend_on_referenced_packages
import 'package:url_launcher_platform_interface/link.dart';
// ignore: depend_on_referenced_packages
import 'package:url_launcher_platform_interface/url_launcher_platform_interface.dart';

import '../../support/plugin_server.dart';

class _Browser extends UrlLauncherPlatform with MockPlatformInterfaceMixin {
  final opened = <(String, PreferredLaunchMode)>[];
  bool works = true;

  @override
  LinkDelegate? get linkDelegate => null;

  @override
  Future<bool> launchUrl(String url, LaunchOptions options) async {
    opened.add((url, options.mode));
    return works;
  }
}

Future<void> _pump(WidgetTester tester, Widget child) async {
  tester.view.physicalSize = const Size(1200, 4500);
  addTearDown(tester.view.reset);
  await tester.pumpWidget(MaterialApp(
    localizationsDelegates: AppLocalizations.localizationsDelegates,
    supportedLocales: AppLocalizations.supportedLocales,
    home: child,
  ));
  await tester.pumpAndSettle();
}

Future<void> _openPlugin(WidgetTester tester) async {
  await _pump(tester, const PluginsPage());
  await tester.tap(find.text('Music Assistant'));
  await tester.pumpAndSettle();
}

Finder _field(int index) => find.byType(TextField).at(index);

Future<void> _save(WidgetTester tester) async {
  await tester.pump();
  await tester.tap(find.widgetWithText(ElevatedButton, 'Save'));
  await tester.pumpAndSettle();
}

Object? _sent(PluginServer server) =>
    (jsonDecode(server.to('/plugins/3/settings', 'PUT').last.body) as Map<String, dynamic>)['values'];

void main() {
  testPlugins('the settings lead there only while plugins are on', (tester, server) async {
    await _pump(tester, const Scaffold(body: PluginsSettingsEntry()));
    expect(find.text('Plugins'), findsOneWidget);
    ServerFeatures.current.value = const ServerFeatures();
    await tester.pump();
    expect(find.text('Plugins'), findsNothing);
    expect(server.requests, isEmpty);
  });

  testPlugins('an older server has no plugins', (tester, server) async {
    server.old = true;
    await ServerFeatures.refresh('https://pods.test', 'key');
    await _pump(tester, const Scaffold(body: PluginsSettingsEntry()));
    expect(find.text('Plugins'), findsNothing);
  });

  testPlugins('a plugin is listed with its connection and status', (tester, server) async {
    server.entries.add({'id': 4, 'name': 'Script', 'last_seen': null, 'has_interface': false});
    await _pump(tester, const PluginsPage());
    expect(find.text('Plays on Music Assistant speakers'), findsOneWidget);
    expect(find.text('Connected'), findsOneWidget);
    expect(find.text('Connected, 6 speakers'), findsOneWidget);
    expect(find.text('Script'), findsOneWidget);
    expect(find.text('Never used'), findsOneWidget);

    await tester.tap(find.text('Script'));
    await tester.pumpAndSettle();
    expect(find.text('This plugin has nothing to set up here.'), findsOneWidget);
    expect(server.to('/plugins/4/settings'), isEmpty);
  });

  testPlugins('without plugins it says they are created on the web', (tester, server) async {
    server
      ..entries = []
      ..interfaces = [];
    await _pump(tester, const PluginsPage());
    expect(find.text('No plugins yet'), findsOneWidget);
    expect(find.textContaining('web app'), findsOneWidget);
  });

  testPlugins('more plugins are found in the browser, not by the app', (tester, server) async {
    final before = UrlLauncherPlatform.instance;
    final browser = UrlLauncherPlatform.instance = _Browser();
    addTearDown(() => UrlLauncherPlatform.instance = before);
    await _pump(tester, const PluginsPage());
    await tester.tap(find.text('Browse plugins'));
    await tester.pumpAndSettle();
    server
      ..entries = []
      ..interfaces = [];
    await _pump(tester, const PluginsPage(key: ValueKey('empty')));
    expect(browser.opened, hasLength(1), reason: 'only when asked for');
    browser.works = false;
    await tester.tap(find.text('Browse plugins'));
    await tester.pumpAndSettle();
    const page = ('https://www.pinepods.online/plugins', PreferredLaunchMode.externalApplication);
    expect(browser.opened, [page, page]);
    expect(find.text("Couldn't open https://www.pinepods.online/plugins"), findsOneWidget);
    expect(server.requests.map((r) => r.url.host).toSet(), {'pods.test'});
  });

  testPlugins('turned off meanwhile', (tester, server) async {
    server.enabled = false;
    await _pump(tester, const PluginsPage());
    expect(find.text('Plugins are turned off on this server'), findsOneWidget);
    final paths = server.requests.map((r) => r.url.path);
    expect(paths, contains('/api/data/config'));
    expect(paths.where((p) => p.contains('plugin')), isEmpty);
  });

  testPlugins('the form has every kind of setting, and only changes are sent', (tester, server) async {
    await _openPlugin(tester);
    expect(find.text('Server address (required)'), findsOneWidget);
    expect(find.text('Where Music Assistant runs.'), findsOneWidget);
    expect(find.text('http://192.168.1.5:8095', skipOffstage: false), findsOneWidget, reason: 'the placeholder');
    expect(find.text('Between 0 and 100'), findsOneWidget);
    expect(find.text('From the future'), findsNothing);
    expect(find.textContaining('goes to Music Assistant'), findsOneWidget);
    expect(tester.widget<ElevatedButton>(find.widgetWithText(ElevatedButton, 'Save')).onPressed, isNull);

    await tester.enterText(_field(1), '45');
    await tester.tap(find.byType(Switch));
    await tester.tap(find.text('High'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Low').last);
    await tester.pumpAndSettle();
    await _save(tester);
    expect(_sent(server), {'volume': 45, 'announce': true, 'quality': 'low'});
    expect(find.text('Settings saved'), findsOneWidget);
  });

  testPlugins('a secret is never shown, and is replaced or cleared', (tester, server) async {
    server.settings[1] = {...server.settings[1], 'value': 'hunter2'};
    await _openPlugin(tester);
    expect(find.textContaining('hunter2'), findsNothing);
    expect(find.text('A value is stored. It is never shown.'), findsNWidgets(2));
    expect(find.text('Clear'), findsOneWidget, reason: 'the required one can only be replaced');

    await tester.tap(find.text('Replace').first);
    await tester.pumpAndSettle();
    final input = tester.widget<TextField>(_field(1));
    expect(input.obscureText, isTrue);
    expect(input.controller!.text, isEmpty);
    await tester.enterText(_field(1), 'fresh');
    await tester.tap(find.text('Clear'));
    await tester.pumpAndSettle();
    expect(find.text('Removed when you save.'), findsOneWidget);
    await _save(tester);
    expect(_sent(server), {'token': 'fresh', 'pin': null});
    expect(find.text('fresh'), findsNothing);
    expect(find.text('A value is stored. It is never shown.'), findsNWidgets(2));
  });

  testPlugins('an emptied text is stored empty', (tester, server) async {
    server.settings[0] = {...server.settings[0], 'required': false, 'default': 'http://default'};
    await _openPlugin(tester);
    await tester.enterText(_field(0), '');
    await _save(tester);
    expect(_sent(server), {'url': ''});
  });

  testPlugins("what can't be right isn't sent", (tester, server) async {
    await _openPlugin(tester);
    await tester.enterText(_field(0), '');
    await tester.enterText(_field(1), '400');
    await _save(tester);
    expect(find.text('This is needed.'), findsOneWidget);
    expect(find.text('Between 0 and 100'), findsOneWidget, reason: 'the error instead of the help');
    await tester.enterText(_field(0), 'x' * 2001);
    await tester.enterText(_field(1), 'loud');
    await _save(tester);
    expect(find.text('This is too long.'), findsOneWidget);
    expect(find.text("This isn't valid."), findsOneWidget);
    expect(server.to('/plugins/3/settings', 'PUT'), isEmpty);
  });

  testPlugins("the server's objections are shown at their settings", (tester, server) async {
    server.saved = (400, {
      'error': 'invalid_settings',
      'fields': {'url': 'invalid', 'volume': 'out_of_range', 'announce': 'something_new'},
    });
    await _openPlugin(tester);
    await tester.enterText(_field(1), '45');
    await _save(tester);
    expect(find.text("This isn't valid."), findsNWidgets(2));
    expect(find.text('Between 0 and 100'), findsOneWidget);
    expect(find.text('45'), findsOneWidget, reason: 'what was typed stays');

    // Also one that wasn't changed, or isn't filled in on this page's say.
    server.saved = (400, {'error': 'invalid_settings', 'fields': {'token': 'required'}});
    await _save(tester);
    expect(find.text('This is needed.'), findsOneWidget);

    server.saved = (500, const {});
    await _save(tester);
    expect(find.text("Couldn't save the settings."), findsOneWidget);
  });

  testPlugins('actions run from the page, after saving', (tester, server) async {
    server.outcome = (200, const {'ok': false, 'reason': 'timeout'});
    await _openPlugin(tester);
    expect(find.text('Send to kitchen'), findsNothing, reason: 'not for this place');
    await tester.enterText(_field(1), '45');
    await tester.tap(find.text('Test connection'));
    await tester.pumpAndSettle();
    expect(find.text('Save your changes first.'), findsOneWidget);
    expect(server.to('/plugins/3/actions/test', 'POST'), isEmpty);

    await tester.enterText(_field(1), '30');
    await tester.tap(find.text('Test connection'));
    await tester.pumpAndSettle();
    expect(find.text("Music Assistant didn't answer in time."), findsOneWidget);
    expect(jsonDecode(server.to('/plugins/3/actions/test', 'POST').single.body), {'target': {'kind': 'settings'}});
    await tester.pump(const Duration(seconds: 5));
    await tester.pumpAndSettle();
  });

  testPlugins('revoking asks first', (tester, server) async {
    await _openPlugin(tester);
    await tester.tap(find.text('Revoke'));
    await tester.pumpAndSettle();
    expect(find.text('Revoke Music Assistant?'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(server.to('/plugins/3', 'DELETE'), isEmpty);

    await tester.tap(find.text('Revoke'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Revoke').last);
    await tester.pumpAndSettle();
    expect(server.to('/plugins/3', 'DELETE'), hasLength(1));
    expect(find.text('No plugins yet'), findsOneWidget);
    expect(PluginService.instance.interfaces.value, isEmpty);
  });
}
