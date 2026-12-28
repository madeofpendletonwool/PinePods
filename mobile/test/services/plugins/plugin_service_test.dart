// What plugins say about themselves, and when the app asks for it.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/entities/plugin.dart';
import 'package:pinepods_mobile/services/nowplaying/nowplaying_service.dart';
import 'package:pinepods_mobile/services/pinepods/server_features.dart';
import 'package:pinepods_mobile/services/plugins/plugin_service.dart';

import '../../support/plugin_server.dart';

Future<void> _settle() => Future<void>.delayed(const Duration(milliseconds: 20));

void main() {
  final service = PluginService.instance;

  group('parsing', () {
    test('settings of every type, without unknown and malformed ones', () {
      final settings = PluginSetting.listFromJson([
        ...allSettings,
        'text',
        null,
        {'type': 'text', 'label': 'No key'},
        {'key': 'empty', 'type': 'select', 'label': 'No options', 'options': 'x'},
      ]);
      expect(settings.map((s) => s.type), [
        PluginSettingType.text,
        PluginSettingType.secret,
        PluginSettingType.secret,
        PluginSettingType.number,
        PluginSettingType.toggle,
        PluginSettingType.select,
      ]);
      expect(settings.map((s) => s.value), ['http://10.0.0.5:8095', null, null, 30.0, false, 'high']);
      expect(PluginSetting.listFromJson({'not': 'a list'}), isEmpty);
    });

    test('a secret the server would send is dropped', () {
      final secret = PluginSetting.fromJson(
          const {'key': 'k', 'type': 'secret', 'label': 'K', 'is_set': true, 'value': 'hunter2', 'default': 'hunter2'})!;
      expect(secret.isSet, isTrue);
      expect(secret.value, isNull);
    });

    test('values of the wrong type are no values', () {
      Object? value(Map<String, Object?> json) => PluginSetting.fromJson({'key': 'k', 'label': 'K', ...json})!.value;
      expect(value({'type': 'number', 'value': 'ten'}), isNull);
      expect(value({'type': 'text', 'value': 4}), isNull);
      expect(value({'type': 'toggle', 'value': 'yes'}), isFalse);
      expect(value({'type': 'select', 'value': 'gone', 'options': [{'value': 'a'}]}), isNull);
    });

    test('actions keep the places this version knows', () {
      final plugin = PluginInterface.fromJson(musicAssistant)!;
      expect(plugin.actionsAt(PluginPlace.settings).map((a) => a.id), ['test']);
      expect(plugin.actionsAt(PluginPlace.episode).map((a) => a.id), ['send', 'all']);
      expect(plugin.actionsAt(PluginPlace.podcast).map((a) => a.id), ['send']);
      final bare = PluginInterface.fromJson(const {
        'id': 4,
        'name': 'Bare',
        'status': {'state': 'sleepy', 'text': 'Zzz'},
        'actions': [{'id': 'x'}, 7, {'id': 'y', 'label': 'Y', 'places': 'episode'}],
      })!;
      expect(bare.state, PluginState.ok);
      expect(bare.actions.single.places, isEmpty);
      expect(PluginInterface.listFromJson([{'name': 'no id'}, 3]), isEmpty);
    });

    test('device controls of every type, without unknown and malformed ones', () {
      final device = NowPlayingDevice.fromJson(const {
        'device_id': 'plugin:3:a',
        'controls': [
          {'id': 'source', 'type': 'select', 'label': 'Source', 'options': [{'value': 'a', 'label': 'A'}], 'value': 'a'},
          {'id': 'night', 'type': 'toggle', 'label': 'Night mode', 'value': true},
          {'id': 'bass', 'type': 'slider', 'label': 'Bass', 'min': -10, 'max': 10, 'step': 1, 'value': 3},
          {'id': 'group', 'type': 'multi_select', 'label': 'Group', 'options': [{'value': 'a'}, {'value': 'b'}], 'value': ['b', 'z', 1]},
          {'id': 'chime', 'type': 'button', 'label': 'Find speaker'},
          {'id': 'colour', 'type': 'colour_wheel', 'label': 'Colour'},
          {'id': 'flat', 'type': 'slider', 'label': 'Flat', 'min': 5, 'max': 5},
          {'id': 'none', 'type': 'select', 'label': 'No options'},
          {'id': 'night', 'type': 'toggle', 'label': 'The same id'},
          {'type': 'toggle', 'label': 'No id'},
          'night',
          null,
        ],
      });
      expect(device.controls.map((c) => (c.id, c.value)).toList().toString(),
          [('source', 'a'), ('night', true), ('bass', 3.0), ('group', ['b']), ('chime', null)].toString());
      expect(NowPlayingDevice.fromJson(const {'device_id': 'a'}).controls, isEmpty);
      expect(NowPlayingDevice.fromJson(const {'device_id': 'a', 'controls': 'x'}).controls, isEmpty);
    });

    test('a slider stays on its steps', () {
      const c = DeviceControl(id: 'a', type: DeviceControlType.slider, label: 'A', min: -1, max: 1, step: 0.1);
      expect(c.onStep(0.3000001), 0.3);
      expect(c.onStep(9), 1);
      expect(jsonEncode(jsonNumber(c.onStep(0.98))), '1');
    });
  });

  group('asking the server', () {
    late PluginServer server;
    setUp(() => server = PluginServer());

    test('nothing while plugins are off', () => server.use(() async {
          ServerFeatures.current.value = const ServerFeatures();
          service.ensureFresh();
          await service.refresh();
          await _settle();
          expect(server.requests, isEmpty);
        }));

    test('once, and again after five minutes', () => server.use(() async {
          var now = DateTime(2026);
          service.clock = () => now;
          service
            ..ensureFresh()
            ..ensureFresh();
          expect(service.interfaces.value, isEmpty, reason: 'nobody waits');
          await _settle();
          expect(service.interfaces.value.single.name, 'Music Assistant');
          expect(server.requests.single.headers['Api-Key'], 'key');
          expect(server.requests.single.url.toString(), 'https://pods.test/api/data/plugins/interfaces');

          now = now.add(const Duration(minutes: 4));
          service.ensureFresh();
          await _settle();
          expect(server.requests, hasLength(1));
          now = now.add(const Duration(minutes: 2));
          service.ensureFresh();
          await _settle();
          expect(server.requests, hasLength(2));
        }));

    test('an older server is asked once', () => server.use(() async {
          server.old = true;
          var now = DateTime(2026);
          service.clock = () => now;
          service.ensureFresh();
          await _settle();
          now = now.add(const Duration(hours: 1));
          service.ensureFresh();
          await _settle();
          expect(server.requests, hasLength(1));
          expect(service.interfaces.value, isEmpty);
          expect(await service.plugins(), isEmpty);
        }));

    test('signing in elsewhere forgets everything, an answer on its way included', () => server.use(() async {
          service.ensureFresh();
          service.signIn('https://other.test', 'key2');
          await _settle();
          expect(service.interfaces.value, isEmpty);
          service.ensureFresh();
          await _settle();
          expect(service.interfaces.value, hasLength(1));
          service.signIn(null, null);
          expect(service.interfaces.value, isEmpty);
        }));

    test('an action says how it went', () => server.use(() async {
          final send = PluginInterface.fromJson(musicAssistant)!.actions[1];
          Future<PluginOutcome> run([PluginTarget target = const PluginTarget.episode(7, isYoutube: true)]) =>
              service.run(3, send, target);
          expect((await run()).message, 'Playing in the kitchen');
          await run(const PluginTarget.podcast(9));
          await run(const PluginTarget.settings());
          expect(server.to('/plugins/3/actions/send', 'POST').map((r) => jsonDecode(r.body)['target']), [
            {'kind': 'episode', 'episode_id': 7, 'is_youtube': true},
            {'kind': 'podcast', 'podcast_id': 9},
            {'kind': 'settings'},
          ]);
          for (final (answer, reason) in [
            ((200, {'ok': false, 'reason': 'offline'}), 'offline'),
            ((404, {}), 'not_found'),
            ((429, {}), 'too_many'),
            ((500, {}), null),
          ]) {
            server.outcome = answer;
            final outcome = await run();
            expect((outcome.ok, outcome.reason), (false, reason));
          }
        }));
  });
}
