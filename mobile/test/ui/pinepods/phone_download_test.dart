// Choosing what to download to the phone, and watching it arrive: nothing big is ever one
// tap away, and everything fits a narrow phone with large text.

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/core/download_plan.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/repository/repository.dart';
import 'package:pinepods_mobile/services/download/download_device.dart';
import 'package:pinepods_mobile/services/download/download_manager.dart';
import 'package:pinepods_mobile/services/download/download_service.dart';
import 'package:pinepods_mobile/services/download/phone_download_store.dart';
import 'package:pinepods_mobile/services/download/phone_downloads.dart';
import 'package:pinepods_mobile/ui/pinepods/download_centre.dart';
import 'package:pinepods_mobile/ui/pinepods/phone_download_sheet.dart';
import 'package:pinepods_mobile/ui/widgets/download_status_bar.dart';
import 'package:pinepods_mobile/ui/widgets/phone_downloads_card.dart';
import 'package:mocktail/mocktail.dart';

import '../../support/phone_downloads.dart';

typedef Chosen = ({List<PinepodsEpisode> episodes, bool mobileData, double? rate});

class _MockRepository extends Mock implements Repository {}

class _IdleService extends Mock implements DownloadService {
  @override
  Stream<DownloadProgress> get updates => const Stream.empty();
}

/// A queue with a fixed state: what the pages show, without anything running.
class _StillQueue extends PhoneDownloads {
  _StillQueue(this.all, {this.done = 0, this.holdReason, this.isPaused = false})
    : super(
        repository: _MockRepository(),
        service: _IdleService(),
        settings: AppSettings.sensibleDefaults,
        freeSpace: () async => 1200000000,
      );

  List<PhoneDownload> all;
  final int done;
  final WaitReason? holdReason;
  final bool isPaused;
  final List<String> calls = [];

  @override
  List<PhoneDownload> get items => all;
  @override
  int get pendingCount => all.where((i) => i.state != PhoneDownloadState.failed).length;
  @override
  int get remainingBytes => all.fold(0, (sum, i) => sum + i.remainingBytes);
  @override
  int get doneCount => done;
  @override
  int get doneBytes => done * 9600000;
  @override
  bool get paused => isPaused;
  @override
  WaitReason? get hold => holdReason;
  @override
  WaitReason waitReason(PhoneDownload item) => holdReason ?? WaitReason.turn;
  @override
  Future<void> cancelAll() async => calls.add('cancelAll');
  @override
  Future<void> cancelGroup(String group) async => calls.add('cancelGroup $group');
  @override
  Future<void> cancel(int episodeId, {bool byUser = true}) async => calls.add('cancel $episodeId');
  @override
  Future<void> retry({int? episodeId, String? group}) async => calls.add('retry $episodeId');
  @override
  Future<void> setPaused(bool value) async => calls.add('paused $value');
  @override
  Future<void> useMobileData() async => calls.add('mobileData');
}

PhoneDownload item(
  int id, {
  PhoneDownloadState state = PhoneDownloadState.waiting,
  DownloadProblem? problem,
  String podcast = 'Some Podcast',
}) => PhoneDownload(
  episode: downloadable(id, podcast: podcast),
  order: id.toDouble(),
  batch: 'b',
  expectedBytes: 9600000,
  state: state,
  problem: problem,
)..started = state == PhoneDownloadState.active;

void main() {
  const gb = 1000 * 1000 * 1000;

  Future<void> show(
    WidgetTester tester,
    Widget child, {
    double width = 360,
    double text = 1,
    Brightness brightness = Brightness.light,
  }) async {
    tester.view.physicalSize = Size(width, 740);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    await tester.pumpWidget(
      MaterialApp(
        theme: ThemeData(brightness: brightness),
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        builder: (context, child) => MediaQuery(
          data: MediaQuery.of(context).copyWith(textScaler: TextScaler.linear(text)),
          child: child!,
        ),
        home: Scaffold(body: child),
      ),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 300));
  }

  /// The sheet over a podcast of [count] episodes; completes with what was chosen.
  Future<Future<Chosen?>> openSheet(
    WidgetTester tester, {
    int count = 700,
    int seconds = 3600,
    DownloadConditions conditions = const DownloadConditions(space: (free: 200 * gb, total: 256 * gb)),
    Set<int> selection = const {},
    double width = 360,
    double text = 1,
  }) async {
    final chosen = Completer<Chosen?>();
    await show(
      tester,
      Builder(
        builder: (context) => TextButton(
          onPressed: () async => chosen.complete(
            await showModalBottomSheet<Chosen>(
              context: context,
              isScrollControlled: true,
              builder: (_) => PhoneDownloadSheet(
                podcastName: 'A podcast with quite a long name that goes on and on',
                artwork: '',
                episodes: [
                  for (var i = 1; i <= count; i++) downloadable(i, day: i, seconds: seconds, completed: i.isEven),
                ],
                selection: selection,
                load: () async => conditions,
              ),
            ),
          ),
          child: const Text('open'),
        ),
      ),
      width: width,
      text: text,
    );
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
    return chosen.future;
  }

  Future<void> choose(WidgetTester tester, DownloadScope scope) async {
    final option = find.byKey(Key('scope-${scope.name}'));
    await tester.ensureVisible(option);
    await tester.tap(option);
    await tester.pumpAndSettle();
  }

  testWidgets('starts with the latest ten, one tap from downloading', (tester) async {
    final chosen = await openSheet(tester);
    expect(find.text('Download 10 episodes'), findsOneWidget);
    await tester.tap(find.byKey(const Key('startdownload')));
    await tester.pumpAndSettle();
    final result = (await chosen)!;
    expect(result.episodes.map((e) => e.episodeId), [for (var i = 700; i > 690; i--) i]);
    expect(result.mobileData, isFalse, reason: 'mobile data is never assumed');
  });

  testWidgets('everything needs a second yes that names number and size', (tester) async {
    final chosen = await openSheet(tester);
    await choose(tester, DownloadScope.everything);
    await tester.tap(find.byKey(const Key('startdownload')));
    await tester.pumpAndSettle();
    expect(find.text('Download 700 episodes, about 40 GB?'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(find.byType(PhoneDownloadSheet), findsOneWidget, reason: 'still choosing');

    await tester.tap(find.byKey(const Key('startdownload')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('confirmlarge')));
    await tester.pumpAndSettle();
    expect((await chosen)!.episodes, hasLength(700));
  });

  testWidgets('a selection is what it starts with, minus what is already here', (tester) async {
    await openSheet(
      tester,
      selection: {1, 2, 3, 4},
      conditions: const DownloadConditions(onPhone: {1}, waiting: {2}, space: (free: 200 * gb, total: 256 * gb)),
    );
    expect(find.text('Download 2 episodes'), findsOneWidget);
    expect(find.text('1 is already on this phone'), findsOneWidget);
    expect(find.text('1 is already being downloaded'), findsOneWidget);
  });

  testWidgets("what doesn't fit can't be started, but what fits is offered", (tester) async {
    final chosen = await openSheet(
      tester,
      conditions: const DownloadConditions(space: (free: 3 * gb, total: 128 * gb)),
    );
    await choose(tester, DownloadScope.everything);
    expect(tester.widget<ButtonStyleButton>(find.byKey(const Key('startdownload'))).enabled, isFalse);
    expect(find.textContaining('more space'), findsOneWidget);
    await tester.tap(find.byKey(const Key('downloadfitting')));
    await tester.pumpAndSettle();
    expect((await chosen)!.episodes, hasLength(34));
  });

  testWidgets('space other downloads still need is not offered again', (tester) async {
    await openSheet(
      tester,
      conditions: const DownloadConditions(
        waitingBytes: 99 * gb,
        paused: true,
        space: (free: 100 * gb, total: 128 * gb),
      ),
    );
    expect(find.text('Waiting downloads still need 99 GB.'), findsOneWidget);
    expect(find.text('Downloads are paused. These wait until you resume.'), findsOneWidget);
    expect(tester.widget<ButtonStyleButton>(find.byKey(const Key('startdownload'))).enabled, isFalse);
  });

  testWidgets('mobile data has a switch of its own', (tester) async {
    final chosen = await openSheet(
      tester,
      conditions: const DownloadConditions(
        network: NetworkKind.mobile,
        wifiOnlySetting: true,
        space: (free: 200 * gb, total: 256 * gb),
      ),
    );
    expect(find.text('On mobile data'), findsOneWidget);
    final toggle = find.byKey(const Key('allowmobiledata'));
    await tester.ensureVisible(toggle);
    await tester.tap(toggle);
    await tester.pumpAndSettle();
    expect(find.textContaining('stays on for everything else'), findsOneWidget);
    await tester.tap(find.byKey(const Key('startdownload')));
    await tester.pumpAndSettle();
    expect((await chosen)!.mobileData, isTrue);
  });

  testWidgets('the sheet fits a narrow phone with large text', (tester) async {
    await openSheet(tester, width: 320, text: 2);
    await choose(tester, DownloadScope.everything);
    expect(tester.takeException(), isNull);
  });

  testWidgets('seven hundred rows build only what is on screen', (tester) async {
    final queue = _StillQueue([
      item(1, state: PhoneDownloadState.active),
      item(2, state: PhoneDownloadState.active),
      for (var i = 3; i <= 700; i++) item(i),
    ], done: 12);
    await show(tester, PhoneDownloadsView(queue: queue));
    expect(find.text('12 of 712'), findsOneWidget);
    expect(find.text('Downloading now'), findsOneWidget);
    expect(find.byTooltip('Cancel').evaluate().length, lessThan(20));
    queue.dispose();
  });

  testWidgets('a failure says why and can be retried or dropped', (tester) async {
    final queue = _StillQueue([item(5, state: PhoneDownloadState.failed, problem: DownloadProblem.gone)], done: 3);
    await show(tester, PhoneDownloadsView(queue: queue));
    expect(find.text('The podcast has removed this file.'), findsOneWidget);
    await tester.tap(find.byTooltip('Retry'));
    await tester.tap(find.byTooltip('Remove'));
    expect(queue.calls, ['retry 5', 'cancel 5']);
    queue.dispose();
  });

  testWidgets('waiting for Wi-Fi is explained, and mobile data asks first', (tester) async {
    final queue = _StillQueue([for (var i = 1; i <= 40; i++) item(i)], holdReason: WaitReason.wifi);
    await show(tester, PhoneDownloadsView(queue: queue));
    expect(find.text('Waiting for Wi-Fi'), findsOneWidget);
    await tester.tap(find.text('Use mobile data'));
    await tester.pumpAndSettle();
    expect(find.textContaining('40 episodes, about 384 MB'), findsOneWidget);
    expect(queue.calls, isEmpty);
    await tester.tap(find.text('Use mobile data').last);
    await tester.pumpAndSettle();
    expect(queue.calls, ['mobileData']);
    queue.dispose();
  });

  testWidgets('cancelling everything asks first', (tester) async {
    final queue = _StillQueue([for (var i = 1; i <= 40; i++) item(i)]);
    await show(tester, PhoneDownloadsView(queue: queue));
    await tester.tap(find.text('Cancel all'));
    await tester.pumpAndSettle();
    expect(find.text('Cancel 40 downloads?'), findsOneWidget);
    await tester.tap(find.text('Keep downloading'));
    await tester.pumpAndSettle();
    expect(queue.calls, isEmpty);
    queue.dispose();
  });

  testWidgets('podcasts are grouped and open one by one', (tester) async {
    final queue = _StillQueue([
      for (var i = 1; i <= 3; i++) item(i, podcast: 'First'),
      for (var i = 4; i <= 6; i++) item(i, podcast: 'Second'),
    ]);
    await show(tester, PhoneDownloadsView(queue: queue));
    expect(find.text('Episode 4'), findsNothing);
    await tester.tap(find.text('Second'));
    await tester.pumpAndSettle();
    expect(find.text('Episode 4'), findsOneWidget);
    expect(find.text('Episode 1'), findsNothing);
    queue.dispose();
  });

  testWidgets('every state fits a narrow phone with large text, light and dark', (tester) async {
    for (final reason in [null, ...WaitReason.values.where((r) => r != WaitReason.turn)]) {
      final queue = _StillQueue(
        [
          item(1, state: PhoneDownloadState.active),
          item(2, state: PhoneDownloadState.failed, problem: DownloadProblem.refused),
          for (var i = 3; i <= 9; i++) item(i),
        ],
        done: 2,
        holdReason: reason,
      );
      await show(
        tester,
        Column(
          children: [
            PhoneDownloadsCard(queue: queue),
            Expanded(child: PhoneDownloadsView(queue: queue)),
            DownloadStatusBar(queue: queue),
          ],
        ),
        width: 320,
        text: 2,
        brightness: reason == null ? Brightness.light : Brightness.dark,
      );
      expect(tester.takeException(), isNull, reason: '$reason');
      queue.dispose();
    }
  });

  testWidgets('the bar shows only while a batch is running', (tester) async {
    Future<void> check(_StillQueue queue, Matcher matcher) async {
      await show(tester, DownloadStatusBar(key: UniqueKey(), queue: queue));
      expect(find.byKey(const Key('downloadstatusbar')), matcher);
      queue.dispose();
    }

    await check(_StillQueue([item(1), item(2)]), findsOneWidget);
    await check(_StillQueue([item(1)]), findsNothing);
    await check(_StillQueue([item(1), item(2)], isPaused: true, holdReason: WaitReason.paused), findsNothing);
    await check(_StillQueue([], done: 5), findsNothing);
  });

  testWidgets('a longer list to the server asks with number and size', (tester) async {
    bool? answer;
    await show(
      tester,
      Builder(
        builder: (context) => Column(
          children: [
            for (final n in [serverConfirmCount, 300])
              TextButton(
                onPressed: () async => answer = await confirmServerDownload(context, [
                  for (var i = 1; i <= n; i++) downloadable(i, seconds: 3600),
                ]),
                child: Text('$n'),
              ),
          ],
        ),
      ),
    );
    await tester.tap(find.text('$serverConfirmCount'));
    await tester.pumpAndSettle();
    expect(answer, isTrue);
    answer = null;
    await tester.tap(find.text('300'));
    await tester.pumpAndSettle();
    expect(find.text('Download 300 episodes to the server?'), findsOneWidget);
    expect(find.textContaining('17 GB'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(answer, isFalse);
  });
}
