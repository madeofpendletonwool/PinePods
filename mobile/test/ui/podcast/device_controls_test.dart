// A plugin's device brings controls of its own: they're drawn by type, show a change at once and
// take it back when the device didn't do it.

import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/nowplaying/nowplaying_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_audio_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/podcast/remote_devices_button.dart';

class _FakeAudio extends Fake implements PinepodsAudioService {}

class _FakeApi extends Fake implements PinepodsService {}

class _FakeService extends Fake implements NowPlayingService {
  @override
  final devices = ValueNotifier<List<NowPlayingDevice>>(const []);
  @override
  final lastCommandError = ValueNotifier<String?>(null);
  @override
  bool get hasLocalPlayback => false;

  final sent = <(String, Object?)>[];
  final answers = <Completer<String?>>[];

  @override
  Future<String?> setControl(NowPlayingDevice device, String id, [Object? value]) {
    sent.add((id, value));
    answers.add(Completer());
    return answers.last.future;
  }
}

const _rooms = [
  {'value': 'bath', 'label': 'Bathroom'},
  {'value': 'office', 'label': 'Office'},
];

Map<String, Object?> _night(Object? value) => {'id': 'night', 'type': 'toggle', 'label': 'Night mode', 'value': value};
Map<String, Object?> _bass(num value) =>
    {'id': 'bass', 'type': 'slider', 'label': 'Bass', 'min': -10, 'max': 10, 'step': 1, 'value': value};

NowPlayingDevice _device(List<Object?> controls) => NowPlayingDevice.fromJson({
      'device_id': 'plugin:3:kitchen',
      'device_name': 'Kitchen',
      'device_type': 'Speaker',
      'capabilities': ['play'],
      'controls': controls,
    });

void main() {
  late _FakeService service;

  setUp(() {
    service = _FakeService();
    GlobalServices.initialize(
        pinepodsAudioService: _FakeAudio(), pinepodsService: _FakeApi(), nowPlayingService: service);
  });

  Future<void> open(WidgetTester tester, List<Object?> controls) async {
    service.devices.value = [_device(controls)];
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Scaffold(
        body: Builder(
          builder: (context) => TextButton(onPressed: () => showRemoteDevices(context), child: const Text('open')),
        ),
      ),
    ));
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
  }

  bool on(WidgetTester tester) => tester.widget<Switch>(find.byType(Switch)).value;

  testWidgets('each kind sends what was picked', (tester) async {
    await open(tester, [
      {'id': 'source', 'type': 'select', 'label': 'Source', 'icon': 'tv', 'options': _rooms, 'value': 'bath'},
      {'id': 'group', 'type': 'multi_select', 'label': 'Play together with', 'options': _rooms, 'value': <String>[]},
      {'id': 'colour', 'type': 'colour_wheel', 'label': 'Colour'},
      7,
      {'id': 'chime', 'type': 'button', 'label': 'Find speaker'},
      _bass(0),
    ]);
    expect(find.text('Colour'), findsNothing);
    expect(find.text('Find speaker'), findsOneWidget, reason: 'four are not folded');

    await tester.tap(find.text('Bathroom'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Office'));
    await tester.pumpAndSettle();
    expect(find.text('Office'), findsOneWidget);

    await tester.tap(find.text('Play together with'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(CheckboxListTile, 'Bathroom'));
    await tester.tap(find.widgetWithText(CheckboxListTile, 'Office'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Done'));
    await tester.pumpAndSettle();
    expect(find.text('Bathroom, Office'), findsOneWidget);

    await tester.tap(find.text('Find speaker'));
    await tester.drag(find.byType(Slider), const Offset(1000, 0));
    await tester.pump();
    expect(find.text('10'), findsOneWidget);
    expect(service.sent.toString(), [('source', 'office'), ('group', ['bath', 'office']), ('chime', null), ('bass', 10)].toString());
  });

  testWidgets('a change shows at once and is put back when it fails', (tester) async {
    await open(tester, [_night(false)]);
    await tester.tap(find.text('Night mode'));
    await tester.pump();
    expect(on(tester), isTrue);
    service.devices.value = [_device([_night(false)])];
    await tester.pump();
    expect(on(tester), isTrue, reason: 'another report from before the change');
    service.answers.single.complete("Kitchen didn't do that.");
    await tester.pumpAndSettle();
    expect(on(tester), isFalse);
  });

  testWidgets('an earlier failure does not undo a later change', (tester) async {
    await open(tester, [_night(false)]);
    await tester.tap(find.byType(Switch));
    await tester.pump();
    await tester.tap(find.byType(Switch));
    await tester.pump();
    await tester.tap(find.byType(Switch));
    await tester.pump();
    expect(service.sent, [('night', true), ('night', false), ('night', true)]);
    service.answers.first.complete('failed');
    await tester.pump();
    expect(on(tester), isTrue);
    service.answers.last.complete(null);
    await tester.pump();
    expect(on(tester), isTrue);

    // The device has the last word.
    service.devices.value = [_device([_night(true)])];
    await tester.pump();
    service.devices.value = [_device([_night(false)])];
    await tester.pump();
    expect(on(tester), isFalse);
  });

  testWidgets('a device that never reports the change shows its own value again', (tester) async {
    await open(tester, [_night(false)]);
    await tester.tap(find.byType(Switch));
    service.answers.single.complete(null);
    await tester.pump(const Duration(seconds: 1));
    expect(on(tester), isTrue);
    await tester.pump(const Duration(seconds: 3));
    expect(on(tester), isFalse);
  });

  testWidgets('a long list is folded', (tester) async {
    await open(tester, [for (var i = 0; i < 12; i++) {..._night(false), 'id': 'n$i', 'label': 'Mode $i'}]);
    expect(find.byType(Switch), findsNWidgets(3));
    await tester.tap(find.text('9 more controls'));
    await tester.pumpAndSettle();
    expect(find.text('Mode 11', skipOffstage: false), findsOneWidget);
    await tester.ensureVisible(find.text('Fewer controls'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Fewer controls'));
    await tester.pumpAndSettle();
    expect(find.byType(Switch), findsNWidgets(3));
  });
}
