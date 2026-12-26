import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/bloc/podcast/audio_bloc.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/ui/podcast/player_position_controls.dart';
import 'package:provider/provider.dart';
import 'package:rxdart/rxdart.dart';

class MockAudioBloc extends Mock implements AudioBloc {}

void main() {
  testWidgets('a live stream shows no slider, an episode does', (tester) async {
    final positions = BehaviorSubject<PositionState>.seeded(
      PositionState(position: Duration.zero, length: Duration.zero, percentage: 0, live: true),
    );
    addTearDown(positions.close);
    final bloc = MockAudioBloc();
    when(() => bloc.playPosition).thenAnswer((_) => positions);

    await tester.pumpWidget(Provider<AudioBloc>.value(
      value: bloc,
      child: MaterialApp(
        localizationsDelegates: AppLocalizations.localizationsDelegates,
        supportedLocales: AppLocalizations.supportedLocales,
        home: const Scaffold(body: PlayerPositionControls()),
      ),
    ));
    await tester.pumpAndSettle();
    expect(find.text('Live'), findsOneWidget);
    expect(find.byType(Slider), findsNothing);

    positions.add(PositionState(position: const Duration(seconds: 5), length: const Duration(seconds: 60), percentage: 8));
    await tester.pumpAndSettle();
    expect(find.text('Live'), findsNothing);
    expect(find.byType(Slider), findsOneWidget);
  });
}
