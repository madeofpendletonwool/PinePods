// What ad detection found, as episode lists and the episode page say it.

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/ui/widgets/pinepods_episode_card.dart';

void main() {
  PinepodsEpisode episode(Map<String, Object?> ads) => PinepodsEpisode.fromJson({
        'podcastname': 'Show',
        'episodetitle': 'Episode',
        'episodepubdate': '2026-01-01T08:00:00',
        'episodedescription': '',
        'episodeartwork': '',
        'episodeurl': 'https://example.com/1.mp3',
        'episodeduration': 3600,
        'episodeid': 1,
        'completed': false,
        'saved': false,
        'queued': false,
        'downloaded': false,
        'is_youtube': false,
        ...ads,
      });

  Future<(String?, String?)> texts(WidgetTester tester, Map<String, Object?> ads) async {
    late (String?, String?) result;
    await tester.pumpWidget(MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: Builder(builder: (context) {
        result = (adSummaryText(context, episode(ads)), adSummaryText(context, episode(ads), showNone: true));
        return const SizedBox();
      }),
    ));
    return result;
  }

  testWidgets('says what was found, and what waits for review', (tester) async {
    expect(await texts(tester, {}), (null, null), reason: 'an older server, or not scanned');
    expect(await texts(tester, {'ads_detected': true}), (null, 'No ads found'), reason: 'only on the episode page');

    final found = {'ads_detected': true, 'ads_found': 4, 'ad_count': 4, 'ad_seconds': 947.0};
    expect(await texts(tester, found), ('4 ads · 15m', '4 ads · 15m'));

    final waiting = {'ads_detected': true, 'ads_found': 4, 'ad_count': 1, 'ad_seconds': 60.0, 'ads_pending': 3};
    expect(await texts(tester, waiting), ('3 ads to review', '3 ads to review'));

    expect(await texts(tester, {'ads_detected': true, 'ads_found': 2}), (null, null), reason: 'all rejected');
  });
}
