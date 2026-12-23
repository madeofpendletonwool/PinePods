import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/entities/queue_order.dart';

import '../support/factories.dart';

void main() {
  final queue = [
    buildPinepodsEpisode(episodeId: 1, episodeDuration: 1000, listenDuration: 0),
    buildPinepodsEpisode(episodeId: 2, episodeDuration: 600, listenDuration: 200),
    buildPinepodsEpisode(episodeId: 3, episodeDuration: 5000, completed: true),
    // Past the end, as with a wrong feed duration.
    buildPinepodsEpisode(episodeId: 4, episodeDuration: 100, listenDuration: 150),
  ];

  test('saved progress and finished episodes are taken off', () {
    expect(queueTimeLeft(queue), const Duration(seconds: 1400));
    expect(queueTimeLeft([]), Duration.zero);
  });

  test('the playing episode counts from where it is now', () {
    const position = Duration(seconds: 250);
    expect(queueTimeLeft(queue, playing: (episodeId: 1, isYoutube: false, position: position)),
        const Duration(seconds: 1150));
    expect(queueTimeLeft(queue, playing: (episodeId: 1, isYoutube: true, position: position)),
        const Duration(seconds: 1400));
  });
}
