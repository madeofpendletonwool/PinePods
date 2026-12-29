// Which episodes a bulk download covers, and what it says it will cost.

import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/core/download_plan.dart';

import '../support/phone_downloads.dart';

void main() {
  const gb = 1000 * 1000 * 1000;
  final episodes = [for (var i = 1; i <= 700; i++) downloadable(i, day: i, completed: i.isEven)]..shuffle();
  List<int> ids(
    DownloadScope scope, {
    int latest = 10,
    Set<int> selection = const {},
    DateTime? from,
    DateTime? to,
  }) => [
    for (final e in episodesIn(scope, episodes, latest: latest, selection: selection, from: from, to: to)) e.episodeId,
  ];

  test('each choice covers the right episodes, newest first', () {
    expect(ids(DownloadScope.latest, latest: 3), [700, 699, 698]);
    expect(ids(DownloadScope.unplayed).take(2), [699, 697]);
    expect(ids(DownloadScope.unplayed), hasLength(350));
    expect(ids(DownloadScope.selection, selection: {5, 9}), [9, 5]);
    expect(ids(DownloadScope.everything), hasLength(700));
  });

  test('a period includes both of its days', () {
    final day = DateTime.parse(downloadable(0, day: 20).episodePubDate).toLocal();
    final from = DateTime(day.year, day.month, day.day);
    expect(ids(DownloadScope.dates, from: from, to: from.add(const Duration(days: 2))), [22, 21, 20]);
    expect(ids(DownloadScope.dates), isEmpty);
  });

  test('episodes that are not on the server have nothing to download', () {
    expect(episodesIn(DownloadScope.everything, [downloadable(0), downloadable(4)]), hasLength(1));
  });

  test('sizes come from the length, or from what this podcast turned out to be', () {
    final hour = downloadable(1, seconds: 3600);
    expect(estimateBytes(hour), 3600 * typicalAudioRate);
    expect(estimateBytes(hour, rate: 8000), 3600 * 8000);
    expect(estimateBytes(downloadable(1, seconds: 0)), greaterThan(0));
  });

  test('what is here or on its way is left out and counted', () {
    final plan = DownloadPlan.of(
      [
        for (var i = 1; i <= 5; i++) downloadable(i),
        downloadable(6, youtube: true),
        downloadable(7, youtube: true, downloaded: true),
      ],
      onPhone: {1, 2},
      waiting: {3},
    );
    expect([plan.count, plan.alreadyOnPhone, plan.alreadyWaiting, plan.unavailable, plan.skipped], [3, 2, 1, 1, 4]);
  });

  test('a batch is large by number or by size', () {
    DownloadPlan plan(int count, {int seconds = 60}) =>
        DownloadPlan.of([for (var i = 1; i <= count; i++) downloadable(i, seconds: seconds)]);
    expect(plan(largeBatchCount - 1).isLarge, isFalse);
    expect(plan(largeBatchCount).isLarge, isTrue);
    expect(plan(3, seconds: 2 * largeBatchBytes ~/ typicalAudioRate ~/ 3).isLarge, isTrue);
  });

  test('space is kept spare, and the newest that fit are offered', () {
    // 57.6 MB each.
    final chosen = [for (var i = 1; i <= 100; i++) downloadable(i, day: i, seconds: 3600)];
    expect(DownloadPlan.of(chosen, freeBytes: 7 * gb).fits, isTrue);
    final tight = DownloadPlan.of(chosen, freeBytes: 2 * gb);
    expect(tight.fits, isFalse);
    expect(tight.shortBy, 100 * 57600000 + spareBytes - 2 * gb);
    expect(tight.fitting, hasLength(17));
    expect(DownloadPlan.of(chosen, freeBytes: gb ~/ 2).fitting, isEmpty);
    expect(DownloadPlan.of(chosen).fits, isTrue, reason: 'nothing to say when the phone does not tell');
  });

  test('sizes read like a phone shows them', () {
    expect([0, 640 * 1000 * 1000, 3800000000, 38 * gb, 999999999].map(formatBytes), [
      '0 B',
      '640 MB',
      '3.8 GB',
      '38 GB',
      '1.0 GB',
    ]);
  });
}
