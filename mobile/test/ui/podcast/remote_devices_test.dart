// Speakers and TVs in the device sheet: the controls a device has, and what
// it's sent when they're used.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/nowplaying/nowplaying_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_audio_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/podcast/remote_devices_button.dart';

class _FakeAudio extends Fake implements PinepodsAudioService {}

class _FakeApi extends Fake implements PinepodsService {}

class _FakeService extends Fake implements NowPlayingService {
  @override
  final devices = ValueNotifier<List<NowPlayingDevice>>(const []);
  @override
  final lastCommandError = ValueNotifier<String?>(null);
  final sent = <(String, String, Map<String, dynamic>)>[];
  String? outcome;

  @override
  bool hasLocalPlayback = false;

  @override
  Future<String?>? sendPlaybackTo(String targetDeviceId) {
    sent.add((targetDeviceId, 'send', const {}));
    return Future.value(outcome);
  }

  @override
  String sendCommand(String targetDeviceId, String action, [Map<String, dynamic> args = const {}]) {
    sent.add((targetDeviceId, action, args));
    return 'id';
  }

  @override
  Future<String?> playOnDevice(String targetDeviceId, int episodeId, bool isYoutube) async => outcome;
}

NowPlayingDevice _device({
  String type = 'Speaker',
  List<String> capabilities = const ['play', 'pause', 'stop', 'seek', 'next', 'play_episode', 'volume_set', 'volume_mute', 'sleep_timer'],
  Map<String, dynamic> more = const {},
}) =>
    NowPlayingDevice.fromJson({
      'device_id': 'cast:1',
      'device_name': 'Kitchen',
      'device_type': type,
      'episode_id': 7,
      'title': 'An episode',
      'position_sec': 60,
      'duration_sec': 600,
      'playing': false,
      'speed': 1,
      'capabilities': capabilities,
      ...more,
    });

void main() {
  late _FakeService service;

  setUp(() {
    service = _FakeService();
    GlobalServices.initialize(
      pinepodsAudioService: _FakeAudio(),
      pinepodsService: _FakeApi(),
      nowPlayingService: service,
    );
  });

  Future<void> open(WidgetTester tester, NowPlayingDevice device) async {
    service.devices.value = [device];
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(onPressed: () => showRemoteDevices(context), child: const Text('open')),
        ),
      ),
    ));
    await tester.pumpAndSettle();
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
  }

  testWidgets('a speaker has the controls it says it has', (tester) async {
    await open(tester, _device(more: {'volume_level': 30, 'volume_muted': false}));
    expect(find.byIcon(PhosphorIconsRegular.speakerHifi), findsOneWidget);
    expect(find.byIcon(PhosphorIconsRegular.skipForward), findsOneWidget);
    expect(find.byType(Slider), findsNWidgets(2), reason: 'position and volume');
    expect(find.byTooltip('Playback speed'), findsNothing, reason: "this one can't change speed");

    await tester.tap(find.byIcon(PhosphorIconsFill.play));
    await tester.tap(find.byTooltip('Mute'));
    await tester.drag(find.byType(Slider).last, const Offset(60, 0));
    await tester.pump(const Duration(seconds: 3));
    expect(service.sent.map((s) => s.$2), ['play', 'volume_mute', 'volume_set']);
    expect(service.sent.last.$3['volume_level'], greaterThan(30));
  });

  testWidgets('a TV can change speed and stop at a time', (tester) async {
    await open(tester, _device(type: 'TV', capabilities: const ['play', 'pause', 'set_speed', 'sleep_timer']));
    expect(find.byIcon(PhosphorIconsRegular.television), findsOneWidget);
    expect(find.byType(Slider), findsOneWidget, reason: 'it reports no volume');
    await tester.tap(find.text('1.0x'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('1.5x'));
    await tester.pumpAndSettle();
    expect(service.sent.single.$3, {'speed': 1.5});

    await tester.tap(find.byIcon(PhosphorIconsRegular.moon));
    await tester.pumpAndSettle();
    await tester.tap(find.text('30 minutes'));
    await tester.pumpAndSettle();
    expect(service.sent.last.$3, {'mode': 'minutes', 'minutes': 30});
  });

  testWidgets('what plays here can be sent to a speaker, and a failure is said', (tester) async {
    service.hasLocalPlayback = true;
    service.outcome = "Kitchen couldn't be reached";
    await open(tester, _device());
    await tester.tap(find.text('Send to Kitchen'));
    await tester.pumpAndSettle();
    expect(service.sent.single, ('cast:1', 'send', const <String, dynamic>{}));
    expect(find.text('Other devices'), findsNothing, reason: 'the sheet closes');
    expect(find.text("Kitchen couldn't be reached"), findsOneWidget);
  });

  testWidgets("someone else's playback is only 'in use'", (tester) async {
    await open(
      tester,
      NowPlayingDevice.fromJson({
        'device_id': 'cast:1',
        'device_name': 'Kitchen',
        'device_type': 'Speaker',
        'in_use': true,
        'capabilities': ['none'],
      }),
    );
    expect(find.text('In use'), findsOneWidget);
    expect(find.byType(IconButton), findsNothing);
    expect(find.byType(Slider), findsNothing);
  });
}
