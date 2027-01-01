import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/bloc/podcast/audio_bloc.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/sleep.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/ui/widgets/sleep_selector.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:provider/provider.dart';
import 'package:rxdart/rxdart.dart';

class _MockAudioBloc extends Mock implements AudioBloc {}

class _MockSettingsBloc extends Mock implements SettingsBloc {}

void main() {
  late _MockAudioBloc audio;
  late _MockSettingsBloc settingsBloc;
  late BehaviorSubject<AppSettings> settings;

  setUp(() {
    audio = _MockAudioBloc();
    settingsBloc = _MockSettingsBloc();
    settings = BehaviorSubject.seeded(AppSettings.sensibleDefaults());
    when(() => audio.sleepStream).thenAnswer((_) => const Stream.empty());
    when(() => audio.canShake()).thenAnswer((_) async => true);
    when(() => settingsBloc.settings).thenAnswer((_) => settings.stream);
    when(() => settingsBloc.currentSettings).thenAnswer((_) => settings.value);
    when(() => settingsBloc.setKeepSleepTimer).thenReturn((_) {});
    when(() => settingsBloc.setShakeToContinue)
        .thenReturn((v) => settings.add(settings.value.copyWith(shakeToContinue: v)));
    when(() => settingsBloc.setShakeSensitivity)
        .thenReturn((v) => settings.add(settings.value.copyWith(shakeSensitivity: v)));
    when(() => settingsBloc.setSleepFadeSeconds)
        .thenReturn((v) => settings.add(settings.value.copyWith(sleepFadeSeconds: v)));
    when(() => settingsBloc.setTurnToContinue)
        .thenReturn((v) => settings.add(settings.value.copyWith(turnToContinue: v)));
  });

  Future<void> open(WidgetTester tester, {TargetPlatform platform = TargetPlatform.android, double text = 1}) async {
    await tester.pumpWidget(MultiProvider(
      providers: [
        Provider<AudioBloc>.value(value: audio),
        Provider<SettingsBloc>.value(value: settingsBloc),
      ],
      child: MaterialApp(
        theme: ThemeData(platform: platform),
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        builder: (context, child) => MediaQuery(
          data: MediaQuery.of(context).copyWith(textScaler: TextScaler.linear(text)),
          child: child!,
        ),
        home: const Scaffold(body: SleepSelectorWidget()),
      ),
    ));
    await tester.tap(find.byType(IconButton));
    await tester.pumpAndSettle();
  }

  testWidgets('is off, and the rest shows once it is on', (tester) async {
    await open(tester);
    expect(find.text('Shake to continue'), findsOneWidget);
    expect(find.text('Medium'), findsNothing);
    // There, but only for use with shakes.
    await tester.tap(find.text('Also on flip'));
    expect(settings.value.turnToContinue, isFalse);
    verifyNever(() => audio.tryShake(true));

    await tester.tap(find.text('Shake to continue'));
    await tester.pumpAndSettle();
    expect(tester.widget<FilterPill>(find.widgetWithText(FilterPill, 'Medium')).selected, isTrue);
    expect(settings.value.turnToContinue, isFalse);
    verify(() => audio.tryShake(true)).called(1);

    // Each change is passed on, to be tried at once.
    await tester.ensureVisible(find.text('High'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('High'));
    await tester.pumpAndSettle();
    expect(settings.value.shakeSensitivity, ShakeSensitivity.high);
    await tester.ensureVisible(find.text('Also on flip'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Also on flip'));
    await tester.pumpAndSettle();
    expect(settings.value.turnToContinue, isTrue);
    verify(() => audio.tryShake(true)).called(2);
  });

  testWidgets('the length of the fade-out is saved when the slider is let go', (tester) async {
    for (final platform in [TargetPlatform.android, TargetPlatform.iOS]) {
      settings.add(AppSettings.sensibleDefaults());
      await open(tester, platform: platform);
      expect(find.text('8 sec'), findsOneWidget);
      final slider = find.byType(Slider);
      await tester.ensureVisible(slider);
      await tester.pumpAndSettle();
      final drag = await tester.startGesture(tester.getCenter(slider));
      await drag.moveBy(const Offset(2000, 0));
      await tester.pump();
      expect(find.text('30 sec'), findsOneWidget);
      expect(settings.value.sleepFadeSeconds, 8);
      await drag.up();
      await tester.pumpAndSettle();
      expect(settings.value.sleepFadeSeconds, 30);
      await tester.drag(slider, const Offset(-2000, 0));
      await tester.pumpAndSettle();
      expect(settings.value.sleepFadeSeconds, 5);
      await tester.pumpWidget(const SizedBox());
    }
  });

  testWidgets('closing the menu stops trying', (tester) async {
    settings.add(settings.value.copyWith(shakeToContinue: true));
    await open(tester);
    verify(() => audio.tryShake(true)).called(1);
    verifyNever(() => audio.tryShake(false));
    Navigator.of(tester.element(find.text('Sleep Timer'))).pop();
    await tester.pumpAndSettle();
    verify(() => audio.tryShake(false)).called(1);
  });

  testWidgets('is not there on iOS', (tester) async {
    await open(tester, platform: TargetPlatform.iOS);
    expect(find.text('Keep sleep timer on'), findsOneWidget);
    expect(find.text('Shake to continue'), findsNothing);
    verifyNever(() => audio.canShake());
  });

  testWidgets('is not there without an accelerometer', (tester) async {
    when(() => audio.canShake()).thenAnswer((_) async => false);
    await open(tester);
    expect(find.text('Shake to continue'), findsNothing);
  });

  testWidgets('fits a small screen with large text and scrolls to the last timer', (tester) async {
    tester.view
      ..physicalSize = const Size(320, 480)
      ..devicePixelRatio = 1;
    addTearDown(tester.view.reset);
    settings.add(settings.value.copyWith(shakeToContinue: true, turnToContinue: true));
    await open(tester, text: 2);
    expect(tester.takeException(), isNull);
    await tester.scrollUntilVisible(find.text('5 episodes'), 200, scrollable: find.byType(Scrollable).last);
    await tester.ensureVisible(find.text('5 episodes'));
    await tester.pumpAndSettle();
    expect(find.text('5 episodes').hitTestable(), findsOneWidget);
    expect(tester.takeException(), isNull);
  });
}
