// Times as typed and shown, grouping, and the editor's checks.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/entities/listening_note.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/ui/pinepods/listening_notes.dart';

void main() {
  test('typed times are understood', () {
    expect(parseNoteTime('1:23'), 83);
    expect(parseNoteTime('1:02:03'), 3723);
    expect(parseNoteTime(' 90 '), 90);
    for (final bad in ['', 'abc', '1:', '-1:00', '1:2:3:4', 'NaN', 'Infinity']) {
      expect(parseNoteTime(bad), isNull, reason: bad);
    }
  });

  test('an untouched time field keeps its time', () {
    for (final seconds in [0.0, 5.0, 83.4, 3723.9, 7199.0]) {
      expect(parseNoteTime(editableNoteTime(seconds)), seconds);
    }
    expect(formatNoteTime(3725.5), '1:02:05');
  });

  test('neighbouring notes on one episode are grouped, whatever ids they share with a video', () {
    ListeningNote on(NoteItem item, String id) => ListeningNote(clientId: id, item: item, episodeId: 1);
    final groups = groupNotes([on(NoteItem.episode, 'a'), on(NoteItem.episode, 'b'), on(NoteItem.video, 'c')]);
    expect(groups.map((g) => g.length), [2, 1]);
  });

  Future<void> open(WidgetTester tester, ListeningNote note) => tester.pumpWidget(MaterialApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: Scaffold(body: NoteEditor(note: note, mode: NoteEditorMode.create)),
      ));

  testWidgets('a note on a whole podcast has no times and needs words', (tester) async {
    await open(tester, const ListeningNote(clientId: 'a', item: NoteItem.podcast, podcastId: 3));
    expect(find.text('Note on this podcast'), findsOneWidget);
    expect(find.byType(TextField), findsOneWidget);
    await tester.tap(find.text('Save'));
    await tester.pump();
    expect(find.text('Write something first'), findsOneWidget);
  });

  testWidgets('a highlight has to end after it starts', (tester) async {
    await open(tester, const ListeningNote(clientId: 'a', item: NoteItem.episode, episodeId: 3, start: 65, end: 90));
    expect(find.text('1:05'), findsOneWidget);
    await tester.enterText(find.widgetWithText(TextField, '1:30'), '1:00');
    await tester.tap(find.text('Save'));
    await tester.pump();
    expect(find.text('The end must be after the start'), findsOneWidget);
    await tester.enterText(find.widgetWithText(TextField, '1:00'), 'soon');
    await tester.tap(find.text('Save'));
    await tester.pump();
    expect(find.text('Enter times as 1:23 or 1:02:03'), findsOneWidget);
  });
}
