// Clips: how lines move their ends, and what the editor and the share sheet show.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/entities/listening_note.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/ui/pinepods/clips.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:shared_preferences/shared_preferences.dart';

ListeningNote clip({ClipShare? share, bool privateFeed = false, bool available = true, String title = 'The best bit'}) => ListeningNote(
    id: 1, clientId: 'a', item: NoteItem.episode, episodeId: 3, start: 65, end: 95,
    title: title, episodeTitle: 'An Episode', share: share, privateFeed: privateFeed, available: available);

void main() {
  setUp(() => SharedPreferences.setMockInitialValues({'clip_length': 60}));

  ClipLine line(double start, double end) => (start: start, end: end, text: '');

  test('pressing a line moves the nearer end of the clip', () {
    expect(clipWithLine(10, 40, line(4, 9)), (start: 4.0, end: 40.0));
    expect(clipWithLine(10, 40, line(42, 47.5)), (start: 10.0, end: 47.5));
    expect(clipWithLine(10, 40, line(14, 18)), (start: 14.0, end: 40.0));
    expect(clipWithLine(10, 40, line(33, 36)), (start: 10.0, end: 36.0));
  });

  test('a clip starts with a whole line', () {
    final lines = [line(0, 5), line(5, 9.5)];
    expect(toLineStart(7.2, lines), 5);
    expect(toLineStart(9.7, lines), 9.7, reason: 'between lines it stays');
  });

  test('a link has an address and an end', () {
    const share = ClipShare(path: '/clip/abc');
    expect(share.address('https://pods.test/'), 'https://pods.test/clip/abc');
    expect(share.isLive, isTrue);
    expect(const ClipShare(path: '/clip/abc', url: 'https://public.test/clip/abc').address('https://pods.test'),
        'https://public.test/clip/abc');
    expect(ClipShare(path: '/clip/abc', expiresAt: DateTime(2020)).isLive, isFalse);
  });

  Future<void> open(WidgetTester tester, Widget child, {double width = 360}) async {
    tester.view.physicalSize = Size(width, 740);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(body: SingleChildScrollView(child: child)),
    ));
    await tester.pumpAndSettle();
  }

  testWidgets('the editor nudges both ends and fits a narrow phone', (tester) async {
    await open(tester, ClipEditor(clip: clip(), justAdded: true), width: 320);
    expect(find.text('The best bit'), findsOneWidget);
    expect(find.text('60 s'), findsOneWidget);
    await tester.tap(find.byTooltip('Start: One second earlier'));
    await tester.pump();
    expect(find.text('1:04'), findsOneWidget);
    await tester.tap(find.byTooltip('End: One second later'));
    await tester.pump();
    expect(find.text('1:36'), findsOneWidget);
    expect(find.text('0:32'), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  test('an accent too close to the background is made readable, others stay', () {
    const background = Color(0xff3b4252);
    double ratio(Color c) => (c.computeLuminance() + 0.05) / (background.computeLuminance() + 0.05);
    final dim = ThemeData.dark().copyWith(primaryColor: const Color(0xff3550af));
    expect(ratio(dim.primaryColor), lessThan(4.5));
    expect(ratio(readableAccent(dim, background)), greaterThanOrEqualTo(4.5));
    final clear = ThemeData.dark().copyWith(primaryColor: const Color(0xfff9e2af));
    expect(readableAccent(clear, background), clear.primaryColor);
  });

  testWidgets('a clip named after its episode shows an empty title', (tester) async {
    await open(tester, ClipEditor(clip: clip(title: 'An Episode')));
    expect(tester.widget<TextField>(find.byType(TextField)).controller!.text, isEmpty);
    expect(find.text('60 s'), findsNothing, reason: 'lengths are for clips just made');
  });

  FilledButton create(WidgetTester tester) =>
      tester.widget<FilledButton>(find.ancestor(of: find.text('Create link'), matching: find.bySubtype<FilledButton>()));

  testWidgets('a private feed has to be confirmed before a link is made', (tester) async {
    await open(tester, ClipShareSheet(clip: clip()));
    expect(create(tester).onPressed, isNotNull);

    await tester.pumpWidget(const SizedBox());
    await open(tester, ClipShareSheet(clip: clip(privateFeed: true)));
    expect(create(tester).onPressed, isNull);
    await tester.tap(find.byType(Checkbox));
    await tester.pump();
    expect(create(tester).onPressed, isNotNull);
  });

  testWidgets('a shared clip shows its link, an expired one offers a new one', (tester) async {
    await open(tester, ClipShareSheet(clip: clip(share: const ClipShare(path: '/clip/abc', url: 'https://p.test/clip/abc'))));
    expect(find.text('https://p.test/clip/abc'), findsOneWidget);
    expect(find.text('Remove link'), findsOneWidget);

    await tester.pumpWidget(const SizedBox());
    await open(tester, ClipShareSheet(clip: clip(share: ClipShare(path: '/clip/abc', expiresAt: DateTime(2020)))));
    expect(find.text('Create link'), findsOneWidget);
  });

  testWidgets('the link of a clip whose podcast is gone can still be removed', (tester) async {
    await open(tester, ClipTile(clip: clip(available: false, share: const ClipShare(path: '/clip/abc'))));
    expect(find.byTooltip('Share clip'), findsOneWidget);

    await open(tester, ClipTile(clip: clip(available: false)));
    expect(find.byTooltip('Share clip'), findsNothing);
  });
}
