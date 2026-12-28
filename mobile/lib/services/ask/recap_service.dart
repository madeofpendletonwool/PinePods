// "Where was I?": after a break, going on with an episode offers a recap of what was heard so
// far. Whether there is one to offer is up to the server; it comes once per start.
import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:pinepods_mobile/services/ask/ask_service.dart';

@immutable
class RecapOffer {
  final int episodeId;

  /// Where the episode was left, in seconds.
  final int position;

  /// Since it was last played.
  final int days;

  /// Once asked for.
  final EpisodeRecap? recap;

  const RecapOffer({required this.episodeId, required this.position, required this.days, this.recap});

  RecapOffer _with(EpisodeRecap? recap) =>
      RecapOffer(episodeId: episodeId, position: position, days: days, recap: recap);
}

class RecapService {
  RecapService._();
  static final RecapService instance = RecapService._();

  static const pollEvery = Duration(seconds: 2);

  AskService get _ask => AskService.instance;

  /// What the card above the player shows. Null most of the time.
  final ValueNotifier<RecapOffer?> offer = ValueNotifier(null);

  Timer? _timer;

  /// Counts starts and dismissals, so an answer about an earlier one is dropped.
  int _round = 0;

  /// The user goes on with an episode at [position] seconds, where they left it.
  Future<void> resumed(int episodeId, double position) async {
    dismiss();
    if (!_ask.feature.value.ready || position < 1) return;
    final round = _round, at = position.floor();
    try {
      final answer = await _ask.recapOffer(episodeId, at);
      if (!answer.offer || round != _round) return;
      offer.value = RecapOffer(episodeId: episodeId, position: at, days: answer.days);
      if (answer.mode == 'auto') await make();
    } catch (_) {
      // Offline, or not something this server does.
    }
  }

  /// Make the recap that's offered. Throws an [AskException] when it can't be started.
  Future<void> make() async {
    final offered = offer.value;
    if (offered == null) return;
    final round = _round;
    offer.value = offered._with(const EpisodeRecap.running());
    try {
      _show(round, await _ask.makeRecap(offered.episodeId, offered.position));
    } catch (_) {
      if (round == _round) offer.value = offered._with(null);
      rethrow;
    }
  }

  void _show(int round, EpisodeRecap recap) {
    final offered = offer.value;
    if (round != _round || offered == null) return;
    offer.value = offered._with(recap);
    if (recap.running) _timer = Timer(pollEvery, () => unawaited(_look(round, offered)));
  }

  Future<void> _look(int round, RecapOffer offered) async {
    try {
      _show(round, await _ask.recap(offered.episodeId, offered.position));
    } on AskException catch (e) {
      if (e.gone || e.notFound) return dismiss();
      // No connection for a moment.
      if (round == _round) _timer = Timer(pollEvery, () => unawaited(_look(round, offered)));
    }
  }

  void dismiss() {
    _round++;
    _timer?.cancel();
    offer.value = null;
  }
}
