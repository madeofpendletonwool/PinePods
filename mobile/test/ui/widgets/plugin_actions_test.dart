// What plugins offer in an episode's and a podcast's menu.

import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/entities/plugin.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/pinepods/server_features.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/widgets/episode_context_menu.dart';
import 'package:pinepods_mobile/ui/widgets/plugin_actions.dart';

import '../../support/factories.dart';
import '../../support/plugin_server.dart';

Widget _app(Widget Function(BuildContext) body) => MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(body: Builder(builder: body)),
    );

Future<void> _episodeMenu(WidgetTester tester) async {
  await tester.pumpWidget(_app((context) => TextButton(
        child: const Text('open'),
        onPressed: () => showDialog<void>(
          context: context,
          builder: (dialog) => EpisodeContextMenu(
            episode: buildPinepodsEpisode(episodeId: 7),
            onDismiss: () => Navigator.of(dialog).pop(),
          ),
        ),
      )));
  await tester.tap(find.text('open'));
}

Future<void> _pick(WidgetTester tester, String action) async {
  await tester.ensureVisible(find.text(action));
  await tester.tap(find.text(action));
  await tester.pump();
  await tester.pump(const Duration(milliseconds: 400));
}

Future<void> _snackBarsGone(WidgetTester tester) async {
  await tester.pump(const Duration(seconds: 60));
  await tester.pumpAndSettle();
}

void main() {
  testPlugins('the menu opens without waiting, and what the server says is added', (tester, server) async {
    await _episodeMenu(tester);
    await tester.pump();
    expect(find.text('Save Episode'), findsOneWidget);
    expect(find.text('Music Assistant'), findsNothing);
    await tester.pumpAndSettle();
    expect(find.text('Music Assistant'), findsOneWidget);
    expect(find.text('Send to kitchen'), findsOneWidget);
    expect(find.text('Test connection'), findsNothing, reason: 'only for the settings');
    expect(find.byIcon(PhosphorIconsRegular.speakerHifi), findsOneWidget);
    expect(
      tester.widget<Icon>(find.descendant(
          of: find.ancestor(of: find.text('Play everywhere'), matching: find.byType(Row)).first,
          matching: find.byType(Icon))).icon,
      PhosphorIconsRegular.plug,
      reason: 'an icon this version does not have',
    );

    await _pick(tester, 'Send to kitchen');
    expect(find.text('Save Episode'), findsNothing, reason: 'the menu closes');
    await tester.pumpAndSettle();
    expect(find.text('Music Assistant: Playing in the kitchen'), findsOneWidget);
    expect(jsonDecode(server.to('/plugins/3/actions/send', 'POST').single.body), {
      'target': {'kind': 'episode', 'episode_id': 7, 'is_youtube': false},
    });

    await tester.tap(find.text('open'));
    await tester.pump();
    expect(find.text('Send to kitchen'), findsOneWidget, reason: 'known by now');
    expect(server.to('/plugins/interfaces'), hasLength(1));
    await _snackBarsGone(tester);
  });

  testPlugins('there is nothing while plugins are off', (tester, server) async {
    ServerFeatures.current.value = const ServerFeatures();
    await _episodeMenu(tester);
    await tester.pumpAndSettle();
    expect(find.text('Save Episode'), findsOneWidget);
    expect(find.text('Music Assistant'), findsNothing);
    expect(server.requests, isEmpty);
  });

  testPlugins('a server without them shows no error', (tester, server) async {
    server.old = true;
    await _episodeMenu(tester);
    await tester.pumpAndSettle();
    expect(find.byType(SnackBar), findsNothing);
    expect(find.text('Music Assistant'), findsNothing);
  });

  testPlugins('an action can ask first', (tester, server) async {
    await _episodeMenu(tester);
    await tester.pumpAndSettle();
    await _pick(tester, 'Play everywhere');
    await tester.pumpAndSettle();
    expect(find.text("Stop what's playing?"), findsOneWidget);
    expect(find.text('Music Assistant'), findsOneWidget, reason: 'who asks');
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(server.to('/plugins/3/actions/all', 'POST'), isEmpty);

    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
    await _pick(tester, 'Play everywhere');
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(TextButton, 'Play everywhere'));
    await tester.pumpAndSettle();
    expect(server.to('/plugins/3/actions/all', 'POST'), hasLength(1));
    await _snackBarsGone(tester);
  });

  testPlugins('a failure is said by its reason', (tester, server) async {
    await _episodeMenu(tester);
    await tester.pumpAndSettle();
    for (final (answer, text) in <((int, Object), String)>[
      ((200, {'ok': false, 'reason': 'offline'}), "Music Assistant isn't connected."),
      ((200, {'ok': false, 'reason': 'timeout'}), "Music Assistant didn't answer in time."),
      ((200, {'ok': false, 'reason': 'refused'}), "Music Assistant couldn't do that."),
      ((200, {'ok': false, 'reason': 'refused', 'message': 'No speaker is on'}), 'Music Assistant: No speaker is on'),
      ((200, {'ok': true, 'message': null}), 'Music Assistant: Done'),
      ((404, {}), "Music Assistant can't do that here."),
      ((429, {}), 'That was too often. Try again in a moment.'),
    ]) {
      server.outcome = answer;
      await _pick(tester, 'Send to kitchen');
      await tester.pumpAndSettle();
      expect(find.text(text), findsOneWidget);
      await _snackBarsGone(tester);
      await tester.tap(find.text('open'));
      await tester.pumpAndSettle();
    }
  });

  testPlugins("a podcast's menu has them after its own entries", (tester, server) async {
    await tester.pumpWidget(_app((context) => PopupMenuButton<String>(
          itemBuilder: (_) => const [
            PopupMenuItem(value: 'follow', child: Text('Unfollow')),
            PluginPopupMenuEntry(target: PluginTarget.podcast(9)),
          ],
          child: const Text('options'),
        )));
    await tester.tap(find.text('options'));
    await tester.pumpAndSettle();
    expect(tester.getTopLeft(find.text('Send to kitchen')).dy, greaterThan(tester.getTopLeft(find.text('Unfollow')).dy));
    expect(find.text('Play everywhere'), findsNothing, reason: 'only for episodes');
    await _pick(tester, 'Send to kitchen');
    await tester.pumpAndSettle();
    expect(find.text('Unfollow'), findsNothing);
    expect(jsonDecode(server.to('/plugins/3/actions/send', 'POST').single.body)['target'], {'kind': 'podcast', 'podcast_id': 9});
    await _snackBarsGone(tester);
  });
}
