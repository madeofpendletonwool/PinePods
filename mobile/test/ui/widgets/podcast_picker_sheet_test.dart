import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/entities/podcast.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/ui/widgets/podcast_picker_sheet.dart';

Podcast _podcast(int id, String title) => Podcast(id: id, guid: '', url: 'https://a.test/$id', link: '', title: title);

final _podcasts = [_podcast(1, 'All About Bread'), _podcast(2, 'Bread Show'), _podcast(3, 'Car Talk')];

void main() {
  test('names starting with the search come first', () {
    List<int?> ids(String search) => [for (final p in matchingPodcasts(_podcasts, search)) p.id];
    expect(ids(''), [1, 2, 3]);
    expect(ids(' BREAD'), [2, 1]);
    expect(ids('show bread'), [2]);
    expect(ids('tea'), isEmpty);
  });

  late ({Podcast? podcast})? picked;
  Future<void> open(WidgetTester tester, {int? selected}) async {
    picked = null;
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(
            onPressed: () async =>
                picked = await showPodcastPicker(context, podcasts: Future.value(_podcasts), selected: selected),
            child: const Text('open'),
          ),
        ),
      ),
    ));
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
  }

  testWidgets('typing narrows the list down', (tester) async {
    await open(tester);
    expect(find.text('All podcasts'), findsOneWidget);
    expect(find.text('Car Talk'), findsOneWidget);
    await tester.enterText(find.byType(TextField), 'car');
    await tester.pumpAndSettle();
    expect(find.text('All podcasts'), findsNothing);
    expect(find.text('Bread Show'), findsNothing);
    await tester.tap(find.text('Car Talk'));
    await tester.pumpAndSettle();
    expect(picked?.podcast?.id, 3);
  });

  testWidgets('no match is said, and all podcasts can be chosen again', (tester) async {
    await open(tester, selected: 3);
    await tester.enterText(find.byType(TextField), 'zzz');
    await tester.pumpAndSettle();
    expect(find.text('No podcasts match "zzz"'), findsOneWidget);
    await tester.enterText(find.byType(TextField), '');
    await tester.pumpAndSettle();
    await tester.tap(find.text('All podcasts'));
    await tester.pumpAndSettle();
    expect(picked, isNotNull);
    expect(picked!.podcast, isNull);
  });
}
