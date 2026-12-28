// Sorting the queue on the server, and the account's queue auto-play setting (#754).

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/entities/queue_order.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/services/settings/mobile_settings_service.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  PinepodsService serviceWith(Future<http.Response> Function(http.Request) handler) =>
      PinepodsService(client: MockClient(handler))..setCredentials('https://pods.example.com', 'key-1');

  group('sortQueue', () {
    test('asks for the order and names the playing episode', () async {
      final sent = <http.Request>[];
      final service = serviceWith((request) async {
        sent.add(request);
        return http.Response('{"data": []}', 200);
      });
      expect(await service.sortQueue(3, QueueOrder.smartShuffle, playing: (episodeId: 9, isYoutube: true)), isTrue);
      expect(await service.sortQueue(3, QueueOrder.byPodcast), isTrue);
      expect(sent.first.url.path, '/api/data/sort_queue');
      expect(jsonDecode(sent[0].body),
          {'user_id': 3, 'order': 'smart_shuffle', 'playing_episode_id': 9, 'playing_is_youtube': true});
      expect(jsonDecode(sent[1].body), {'user_id': 3, 'group_by_podcast': true});
    });

    test('an old server is told apart from a failure', () async {
      expect(await serviceWith((_) async => http.Response('', 404)).sortQueue(3, QueueOrder.shuffle), isFalse);
      expect(serviceWith((_) async => http.Response('', 500)).sortQueue(3, QueueOrder.shuffle), throwsException);
    });
  });

  group('add to the bottom of the queue', () {
    Future<List<http.Request>> add(String version, String? position) async {
      final sent = <http.Request>[];
      final service = serviceWith((request) async {
        sent.add(request);
        return http.Response(
          jsonEncode(switch (request.url.pathSegments.last) {
            'get_pinepods_version' => {'data': version},
            // Where a server that ignores the position puts it.
            'get_queued_episodes' => {
                'data': [
                  for (final (id, video) in [(7, false), (1, false), (7, true)])
                    {'episodeid': id, 'is_youtube': video, 'episodetitle': '$id'},
                ],
              },
            _ => {'data': 'ok', 'message': 'ok'},
          }),
          200,
        );
      });
      expect(await service.queueEpisode(7, 3, false, position: position), isTrue);
      return sent;
    }

    test('a server before 0.9.3 is asked to move it there', () async {
      final sent = await add('0.9.2', 'bottom');
      expect(sent.last.url.path, '/api/data/reorder_queue');
      expect(jsonDecode(sent.last.body), {
        'episodes': [
          {'episode_id': 1, 'is_youtube': false},
          {'episode_id': 7, 'is_youtube': true},
          {'episode_id': 7, 'is_youtube': false},
        ],
      });
    });

    test('a newer or unknown server does it itself', () async {
      for (final version in ['0.9.3', '0.10.0', '1.0.0', 'nightly']) {
        final sent = await add(version, 'bottom');
        expect(jsonDecode(sent.first.body)['position'], 'bottom');
        expect(sent.map((r) => r.url.pathSegments.last), isNot(contains('reorder_queue')), reason: version);
      }
    });

    test('the top needs nothing more', () async {
      expect(await add('0.9.2', 'top'), hasLength(1));
    });
  });

  group('queue auto-play', () {
    late MobileSettingsService settings;
    // The server's side: null is a server without the setting.
    bool? stored;
    var failing = false;
    late List<String> calls;

    Future<SettingsBloc> bloc(Map<String, Object> prefs) async {
      settings = (await MobileSettingsService.instance())!;
      final raw = await SharedPreferences.getInstance();
      await raw.clear();
      for (final e in prefs.entries) {
        await raw.setBool(e.key, e.value as bool);
      }
      settings
        ..pinepodsServer = 'https://pods.example.com'
        ..pinepodsApiKey = 'key-1'
        ..pinepodsUserId = 3;
      calls = [];
      return SettingsBloc(settings, createService: () => PinepodsService(client: MockClient((request) async {
            calls.add('${request.method} ${request.url.path}');
            if (failing) return http.Response('', 500);
            if (stored == null) return http.Response('', 404);
            if (request.method == 'PUT') stored = jsonDecode(request.body)['enabled'] as bool;
            return http.Response(jsonEncode({'user_id': 3, 'enabled': stored}), 200);
          })));
    }

    // Once: the settings service keeps the instance it first got.
    setUpAll(() => SharedPreferences.setMockInitialValues({}));
    setUp(() => failing = false);

    test('the account setting is taken over', () async {
      stored = false;
      final b = await bloc({});
      expect(b.currentSettings.autoPlayQueue, isTrue);
      await b.syncAutoPlayQueue();
      expect(b.currentSettings.autoPlayQueue, isFalse);
      expect(settings.autoPlayQueue, isFalse, reason: 'kept for when the server is away');
      stored = true;
      await b.syncAutoPlayQueue();
      expect(b.currentSettings.autoPlayQueue, isTrue);
    });

    test('off on the device from before the server kept it moves to the account once', () async {
      stored = true;
      final b = await bloc({'autoPlayQueue': false});
      await b.syncAutoPlayQueue();
      expect(stored, isFalse);
      expect(b.currentSettings.autoPlayQueue, isFalse);
      stored = true;
      await b.syncAutoPlayQueue();
      expect(b.currentSettings.autoPlayQueue, isTrue);
    });

    test('changing it saves it to the account, and a failure changes nothing', () async {
      stored = true;
      final b = await bloc({});
      expect(await b.setAutoPlayQueue(false), isTrue);
      expect(stored, isFalse);
      failing = true;
      expect(await b.setAutoPlayQueue(true), isFalse);
      expect(b.currentSettings.autoPlayQueue, isFalse);
      await b.syncAutoPlayQueue();
      expect(b.currentSettings.autoPlayQueue, isFalse);
    });

    test('with an old server it stays a device setting', () async {
      stored = null;
      final b = await bloc({});
      expect(await b.setAutoPlayQueue(false), isTrue);
      await b.syncAutoPlayQueue();
      expect(b.currentSettings.autoPlayQueue, isFalse);
      // Upgraded later: the choice moves over.
      stored = true;
      await b.syncAutoPlayQueue();
      expect(stored, isFalse);
    });

    test('a read that began before a change does not undo it', () async {
      stored = true;
      final b = await bloc({});
      final read = b.syncAutoPlayQueue();
      await b.setAutoPlayQueue(false);
      await read;
      expect(b.currentSettings.autoPlayQueue, isFalse);
    });
  });
}
