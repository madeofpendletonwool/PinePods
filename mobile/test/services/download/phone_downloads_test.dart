// The phone's download queue: a few at a time, across restarts, within the phone's space
// and network, and honest about what went wrong.

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/entities/downloadable.dart';
import 'package:pinepods_mobile/services/download/download_device.dart';
import 'package:pinepods_mobile/services/download/phone_download_store.dart';
import 'package:pinepods_mobile/services/download/phone_downloads.dart';

import '../../support/phone_downloads.dart';

void main() {
  late FakePhone phone;
  final queues = <PhoneDownloads>[];

  Future<PhoneDownloads> open() async {
    final queue = await phone.open();
    queues.add(queue);
    return queue;
  }

  setUp(() => phone = FakePhone());
  tearDown(() {
    for (final q in queues) {
      q.dispose();
    }
    queues.clear();
    phone.dispose();
  });

  Future<void> until(bool Function() done, String what) async {
    for (var i = 0; i < 400 && !done(); i++) {
      await Future<void>.delayed(const Duration(milliseconds: 10));
    }
    expect(done(), isTrue, reason: 'never happened: $what');
  }

  /// Long enough for the queue to have done something it shouldn't.
  Future<void> settle() => Future<void>.delayed(const Duration(milliseconds: 80));

  Future<String?> add(
    PhoneDownloads q,
    Iterable<int> ids, {
    bool mobileData = false,
    bool automatic = false,
    bool first = false,
  }) => q.add([for (final i in ids) downloadable(i)], allowMobileData: mobileData, automatic: automatic, first: first);

  List<int> active(PhoneDownloads q) => [
    for (final i in q.active)
      if (i.taskId != null) i.episodeId,
  ];

  test('a long list is downloaded two at a time, in order', () async {
    final q = await open();
    await add(q, [for (var i = 1; i <= 700; i++) i]);
    await until(() => active(q).length == 2, 'two started');
    await settle();
    // The two are handed over side by side, so either may be first.
    expect(phone.service.started, unorderedEquals([1, 2]));
    for (var i = 1; i <= 20; i++) {
      await until(() => active(q).contains(i), 'episode $i started');
      await phone.service.finish(i);
      await until(() => !q.contains(i), 'episode $i arrived');
    }
    expect(phone.service.most, 2);
    expect(phone.service.started.skip(2).take(18), [for (var i = 3; i <= 20; i++) i]);
    expect([q.doneCount, q.totalCount, q.pendingCount], [20, 700, 680]);
    await until(() => phone.arrived.length == 20, 'all twenty reported');
  }, timeout: const Timeout(Duration(minutes: 2)));

  test('nothing is queued twice', () async {
    final q = await open();
    expect(await add(q, [1, 2, 3]), isNotNull);
    expect(await add(q, [2, 3]), isNull);
    expect(await add(q, [3, 4]), isNotNull);
    expect(q.totalCount, 4);
  });

  test('one episode asked for goes ahead of a waiting batch', () async {
    final q = await open();
    await add(q, [1, 2, 3, 4]);
    await until(() => active(q).length == 2, 'started');
    await add(q, [9], first: true, mobileData: true);
    await phone.service.finish(1);
    await until(() => active(q).contains(9), 'the single episode went first');
  });

  test('the queue is still there after the app was killed', () async {
    var q = await open();
    await add(q, [1, 2, 3, 4]);
    await until(() => active(q).length == 2, 'started');
    q.dispose();
    queues.clear();
    // 1 finished meanwhile, 2 still runs.
    await phone.service.finish(1);

    q = await open();
    expect(q.contains(1), isFalse);
    expect(q.doneCount, 1);
    await until(() => active(q).length == 2, 'carried on');
    expect(phone.service.started, unorderedEquals([1, 2, 3]), reason: '2 is not started again');
    expect(q.waiting.map((i) => i.episodeId), [4]);
  });

  test('a transfer the system lost is started again after a restart', () async {
    var q = await open();
    await add(q, [1]);
    await until(() => active(q).length == 1, 'started');
    q.dispose();
    queues.clear();
    phone.service.running.clear();
    q = await open();
    await until(() => phone.service.started.length == 2, 'started again');
  });

  test('pausing stops transfers and survives a restart', () async {
    var q = await open();
    await add(q, [1, 2, 3]);
    await until(() => active(q).length == 2, 'started');
    await q.setPaused(true);
    expect(q.active, isEmpty);
    expect(phone.service.running, isEmpty);
    expect(q.hold, WaitReason.paused);
    expect(q.isBusy, isFalse);
    q.dispose();
    queues.clear();

    q = await open();
    await settle();
    expect(q.paused, isTrue);
    expect(q.active, isEmpty);
    await q.setPaused(false);
    await until(() => active(q).length == 2, 'resumed');
    expect(q.active.map((i) => i.episodeId), [1, 2]);
  });

  test('a batch waits for Wi-Fi unless mobile data was allowed', () async {
    phone.network = NetworkKind.mobile;
    final q = await open();
    await add(q, [1, 2]);
    await settle();
    expect(phone.service.started, isEmpty);
    expect(q.hold, WaitReason.wifi);
    await q.useMobileData();
    await until(() => active(q).length == 2, 'started on mobile data');
    expect(phone.service.mobileData[1], isTrue);
  });

  test('leaving Wi-Fi sends a batch back to wait, and coming back carries on', () async {
    final q = await open();
    await add(q, [1, 2, 3]);
    await until(() => active(q).length == 2, 'started');
    expect(phone.service.mobileData[1], isFalse);
    phone
      ..network = NetworkKind.metered
      ..changed();
    await until(() => q.active.isEmpty, 'stopped');
    expect(q.hold, WaitReason.wifi);
    phone
      ..network = NetworkKind.wifi
      ..changed();
    await until(() => active(q).length == 2, 'carried on');
  });

  test('downloads stop before the phone is full and carry on once there is room', () async {
    // Each is about 9.6 MB and 1 GB stays spare, so one fits.
    phone.free = 1000 * 1000 * 1000 + 15 * 1000 * 1000;
    final q = await open();
    await add(q, [1, 2, 3]);
    await until(() => active(q).length == 1, 'one started');
    await settle();
    expect(active(q), [1]);
    phone.free = 1000 * 1000 * 1000;
    await phone.service.finish(1);
    await until(() => q.hold == WaitReason.space, 'held for space');
    expect(q.failed, isEmpty);
    phone
      ..free = 50 * 1000 * 1000 * 1000
      ..changed();
    await until(() => active(q).length == 2, 'carried on');
  });

  test('a file the host removed fails with a reason after one fresh look', () async {
    final q = await open();
    var looked = 0;
    phone.refresh = (e) async {
      looked++;
      return null;
    };
    await add(q, [1]);
    await until(() => active(q).length == 1, 'started');
    phone.service.end(1, DownloadState.failed, httpStatus: 404);
    await until(() => phone.service.started.length == 2 && active(q).length == 1, 'tried once more');
    phone.service.end(1, DownloadState.failed, httpStatus: 404);
    await until(() => q.failed.length == 1, 'failed');
    expect(looked, 1);
    expect(q.failed.single.problem, DownloadProblem.gone);
    expect(q.pendingCount, 0);
    expect(phone.repository.findEpisodeByGuid('pinepods_1'), completion(isNull));

    await q.retry(episodeId: 1);
    await until(() => active(q).length == 1, 'retried');
    expect(q.failed, isEmpty);
  });

  test('an expired link is fetched again from the server', () async {
    final q = await open();
    phone.refresh = (e) async => downloadable(99);
    await add(q, [1]);
    await until(() => active(q).length == 1, 'started');
    phone.service.end(1, DownloadState.failed, httpStatus: 403);
    await until(() => phone.service.urls[1] == 'https://example.com/99.mp3', 'started with the new address');
    expect(q.items.single.episodeId, 1);
  });

  test('a sign-in page is not an episode', () async {
    final q = await open();
    await add(q, [1]);
    for (var i = 1; i <= 3; i++) {
      await until(() => q.failed.isNotEmpty || (phone.service.started.length == i && active(q).length == 1), 'try $i');
      if (q.failed.isNotEmpty) break;
      await phone.service.finish(1, content: '<!DOCTYPE html><html>Please sign in');
    }
    await until(() => q.failed.length == 1, 'failed');
    expect(q.failed.single.problem, DownloadProblem.notAudio);
    expect(q.doneCount, 0);
    expect(phone.service.file(1).existsSync(), isFalse);
  });

  test('a host that is down holds its podcast instead of failing it', () async {
    phone.retryDelay = const Duration(minutes: 5);
    final q = await open();
    phone.service.refuse.addAll({1: DownloadProblem.unreachable, 2: DownloadProblem.unreachable});
    await add(q, [1, 2, 3, 4, 5]);
    await until(() => q.hold == WaitReason.host, 'held');
    await settle();
    expect(phone.service.started.length, 2, reason: 'the rest is not tried one by one');
    expect(q.failed, isEmpty);
    await q.add([downloadable(20, podcast: 'Another')], allowMobileData: false);
    await until(() => active(q).contains(20), 'another podcast is not held up');
    phone.service.refuse.clear();
    await q.retry(episodeId: -1);
    await until(() => active(q).length == 2, 'tried again when asked');
  });

  test("a broken server copy falls back to the podcast's own file", () async {
    final q = await open();
    phone.serverUrl = (e) => 'https://pods.test/stream/${e.episodeId}';
    await add(q, [1]);
    await until(() => active(q).length == 1, 'started');
    expect(phone.service.urls[1], 'https://pods.test/stream/1');
    phone.service.end(1, DownloadState.failed, httpStatus: 500);
    await until(() => phone.service.urls[1] == 'https://example.com/1.mp3', 'the feed was used');
  });

  test('what the system stopped is tried again', () async {
    final q = await open();
    await add(q, [1]);
    await until(() => active(q).length == 1, 'started');
    phone.service.end(1, DownloadState.cancelled);
    await until(() => phone.service.started.length == 2, 'started again');
    expect(q.failed, isEmpty);
  });

  test('a pause ends once there is nothing left to pause', () async {
    final q = await open();
    await add(q, [1, 2, 3]);
    await q.setPaused(true);
    await q.cancel(1);
    expect(q.paused, isTrue);
    await q.cancelAll();
    expect(q.paused, isFalse);
    await add(q, [4]);
    await until(() => active(q).contains(4), 'the next one started');
  });

  test('undo takes back the whole batch, also what has arrived', () async {
    final q = await open();
    await add(q, [1]);
    final batch = await add(q, [2, 3, 4]);
    await until(() => active(q).length == 2, 'started');
    await phone.service.finish(2);
    await until(() => !q.contains(2), 'arrived');
    await q.undo(batch!);
    expect(q.items.map((i) => i.episodeId), [1]);
    expect(phone.service.file(2).existsSync(), isFalse);
    expect(await phone.repository.findEpisodeByGuid('pinepods_2'), isNull);
  });

  test('one episode, one podcast or everything can be cancelled', () async {
    final q = await open();
    await add(q, [1, 2, 3, 4]);
    await q.add([downloadable(20, podcast: 'Another'), downloadable(21, podcast: 'Another')], allowMobileData: false);
    await until(() => active(q).length == 2, 'started');
    await q.cancel(1);
    expect(q.contains(1), isFalse);
    expect(await phone.repository.findEpisodeByGuid('pinepods_1'), isNull);
    await q.cancelGroup('some podcast');
    expect(q.items.map((i) => i.episodeId), [20, 21]);
    await q.cancelAll();
    expect(q.items, isEmpty);
    await settle();
    expect(phone.service.running, isEmpty);
  });

  test('in the background the system holds on to a few until there is Wi-Fi', () async {
    phone.network = NetworkKind.mobile;
    final q = await open();
    await add(q, [for (var i = 1; i <= 30; i++) i]);
    await settle();
    expect(phone.service.started, isEmpty);

    q.setForeground(false);
    await until(() => active(q).length == PhoneDownloads.maxHandedOver, 'handed over');
    expect(phone.service.mobileData.values, everyElement(isFalse));
    expect(q.hold, WaitReason.wifi);

    phone.network = NetworkKind.wifi;
    phone.service.progress(1, 10, 100);
    await until(() => q.hold == null || q.active.any((i) => i.started), 'one is moving');
    await phone.service.finish(1);
    await until(() => !q.contains(1), 'it arrived');
  });

  test("copies from the server aren't left to the system without Wi-Fi", () async {
    phone.network = NetworkKind.mobile;
    phone.serverUrl = (e) => 'https://pods.test/${e.episodeId}';
    final q = await open();
    await add(q, [1, 2]);
    q.setForeground(false);
    await settle();
    expect(phone.service.started, isEmpty);
  });

  test('automatic downloads the user cancelled are not fetched again', () async {
    final q = await open();
    await add(q, [1, 2], automatic: true);
    await add(q, [3]);
    await q.cancel(1, byUser: false);
    await q.cancelAll();
    expect(phone.unwanted, ['pinepods_2']);
  });

  test('automatic downloads waiting for Wi-Fi keep quiet', () async {
    phone.network = NetworkKind.mobile;
    final q = await open();
    q.describe = (queue) => (title: 'downloading', text: '');
    await add(q, [1, 2], automatic: true);
    await settle();
    expect(q.isBusy, isFalse);
    expect(phone.notifications, isEmpty);
    await add(q, [3]);
    await settle();
    expect(q.isBusy, isTrue);
    expect(phone.notifications, ['downloading']);
  });

  test("signing in to another account doesn't carry the queue over", () async {
    final q = await open();
    await add(q, [1, 2, 3]);
    phone.settings = phone.settings.copyWith(pinepodsUserId: 2);
    await q.accountChanged();
    expect(q.items, isEmpty);
  });

  test('progress is counted without telling every listener', () async {
    final q = await open();
    await add(q, [1, 2, 3]);
    await until(() => active(q).length == 2, 'started');
    phone.service.progress(1, 1000, 10000000);
    await until(() => q.items.first.started, 'arriving');
    var told = 0;
    q.addListener(() => told++);
    for (var i = 1; i <= 100; i++) {
      phone.service.progress(1, i * 50000, 10000000);
    }
    await until(() => q.items.first.receivedBytes == 5000000, 'counted');
    expect(told, 0);
    expect(q.items.first.expectedBytes, 10000000);
  });
}
