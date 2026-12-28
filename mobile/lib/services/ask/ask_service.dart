// Asking about transcripts, episode summaries and catching up on a podcast.
//
// All of it exists only while the server says so: AI is on and a language model answers. The rest
// of the time [AskService.feature] is off and nothing in the app shows a trace of it.
import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:http/http.dart' as http;
import 'package:pinepods_mobile/entities/listening_note.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';

@immutable
class AskFeature {
  final bool ready;

  /// The model runs on a server the admin set up, so questions and passages go there.
  final bool remote;

  const AskFeature({this.ready = false, this.remote = false});

  @override
  bool operator ==(Object other) => other is AskFeature && other.ready == ready && other.remote == remote;

  @override
  int get hashCode => Object.hash(ready, remote);
}

class AskException implements Exception {
  /// The feature isn't there anymore.
  final bool gone;
  final bool notFound;

  /// The server's reason, when it gave one.
  final String? message;

  const AskException({this.gone = false, this.notFound = false, this.message});
}

double? _double(Object? v) => (v as num?)?.toDouble();
List<T> _list<T>(Object? v, T Function(Map<String, dynamic>) read) =>
    [for (final item in v as List? ?? const []) read(item as Map<String, dynamic>)];

class AskEpisode {
  final int id;
  final int podcastId;
  final String title, podcast, artwork, audioUrl, published;
  final int duration;

  /// The server has a copy, which is what a transcript made there fits.
  final bool downloaded;

  AskEpisode.fromJson(Map<String, dynamic> json)
      : id = json['episode_id'] as int,
        podcastId = json['podcast_id'] as int? ?? 0,
        title = json['title'] as String? ?? '',
        podcast = json['podcast'] as String? ?? '',
        artwork = json['artwork'] as String? ?? '',
        audioUrl = json['audio_url'] as String? ?? '',
        published = json['published'] as String? ?? '',
        duration = json['duration'] as int? ?? 0,
        downloaded = json['downloaded'] == true;

  PinepodsEpisode toEpisode() => PinepodsEpisode(
        podcastName: podcast,
        episodeTitle: title,
        episodePubDate: published,
        episodeDescription: '',
        episodeArtwork: artwork,
        episodeUrl: audioUrl,
        episodeDuration: duration,
        episodeId: id,
        podcastId: podcastId,
        completed: false,
        saved: false,
        queued: false,
        downloaded: downloaded,
        isYoutube: false,
      );
}

class AskClaim {
  final String text;

  /// Numbers of entries in [AskAnswer.sources], from 1.
  final List<int> sources;

  AskClaim.fromJson(Map<String, dynamic> json)
      : text = json['text'] as String? ?? '',
        sources = [for (final n in json['sources'] as List? ?? const []) n as int];
}

class AskSource {
  final int episodeId;
  final double? start, end;
  final String text;

  /// From where to where it was said. Older answers don't have the end.
  (double, double)? get stretch {
    final from = start, to = end;
    if (from == null) return null;
    return (from, to != null && to >= from + 1 ? to : from + math.max(5, text.length / 15));
  }

  /// The note, or the clip, already made of this.
  ListeningNote? keptIn(List<ListeningNote> notes, {required bool clip}) => notes.where((n) => n.isClip == clip).where((n) {
        final at = n.start;
        return switch (stretch) {
          (final from, final to) => at != null && at < to - 0.5 && (n.end ?? at + 1) > from + 0.5,
          null => at == null && text.isNotEmpty && n.text.contains(text),
        };
      }).firstOrNull;

  AskSource.fromJson(Map<String, dynamic> json)
      : episodeId = json['episode_id'] as int,
        start = _double(json['start']),
        end = _double(json['end']),
        text = json['text'] as String? ?? '';
}

class AskAnswer {
  final List<AskClaim> claims;
  final List<AskSource> sources;
  final Map<int, AskEpisode> episodes;

  /// Why there are no claims: `no_transcripts` or `no_answer`.
  final String? nothing;
  final int searched;

  AskAnswer.fromJson(Map<String, dynamic> json)
      : claims = _list(json['claims'], AskClaim.fromJson),
        sources = _list(json['sources'], AskSource.fromJson),
        episodes = {for (final e in _list(json['episodes'], AskEpisode.fromJson)) e.id: e},
        nothing = json['nothing'] as String?,
        searched = json['searched'] as int? ?? 0;

  /// The cited episodes in order, each with its sources by time.
  Map<int, List<AskSource>> get byEpisode {
    final groups = <int, List<AskSource>>{};
    for (final s in sources) {
      (groups[s.episodeId] ??= []).add(s);
    }
    for (final g in groups.values) {
      g.sort((a, b) => (a.start ?? 0).compareTo(b.start ?? 0));
    }
    return groups;
  }
}

class AskQuestion {
  final int id, threadId;
  final String question;
  final int? podcastId, episodeId;

  /// `running`, `done` or `failed`.
  final String status;
  final String? stage, error;
  final AskAnswer? answer;

  /// While running: moments that match (no claims yet), then a draft of the answer.
  final AskAnswer? soFar;

  const AskQuestion.started({
    required this.id,
    required this.threadId,
    required this.question,
    this.podcastId,
    this.episodeId,
  })  : status = 'running',
        stage = null,
        error = null,
        answer = null,
        soFar = null;

  AskQuestion.fromJson(Map<String, dynamic> json)
      : id = json['ask_id'] as int,
        threadId = json['thread_id'] as int,
        question = json['question'] as String? ?? '',
        podcastId = json['podcast_id'] as int?,
        episodeId = json['episode_id'] as int?,
        status = json['status'] as String? ?? '',
        stage = json['stage'] as String?,
        error = json['error'] as String?,
        answer = json['answer'] == null ? null : AskAnswer.fromJson(json['answer'] as Map<String, dynamic>),
        soFar = json['so_far'] == null ? null : AskAnswer.fromJson(json['so_far'] as Map<String, dynamic>);

  bool get running => status == 'running';
}

class AskThread {
  final int id, questions;
  final String question;
  final String? about;

  AskThread.fromJson(Map<String, dynamic> json)
      : id = json['thread_id'] as int,
        questions = json['questions'] as int? ?? 1,
        question = json['question'] as String? ?? '',
        about = json['about'] as String?;
}

class EpisodeSummary {
  /// `no_transcript`, `none`, `running`, `ready` or `failed`.
  final String status;
  final double progress;
  final String? stage, error, summary, source;
  final List<({String text, double? start})> points;

  EpisodeSummary.fromJson(Map<String, dynamic> json)
      : status = json['status'] as String? ?? 'no_transcript',
        progress = _double(json['progress']) ?? 0,
        stage = json['stage'] as String?,
        error = json['error'] as String?,
        summary = json['summary'] as String?,
        source = json['source'] as String?,
        points = _list(json['points'], (p) => (text: p['text'] as String? ?? '', start: _double(p['start'])));

  bool get running => status == 'running';
}

/// Chapters made from an episode's transcript.
class EpisodeChapters {
  /// As for [EpisodeSummary].
  final String status;
  final double progress;
  final String? stage, error;
  final List<({String title, double start})> chapters;

  /// The episode has some from its feed or audio file, which are shown instead.
  final bool hasOwn;

  EpisodeChapters.fromJson(Map<String, dynamic> json)
      : status = json['status'] as String? ?? 'no_transcript',
        progress = _double(json['progress']) ?? 0,
        stage = json['stage'] as String?,
        error = json['error'] as String?,
        hasOwn = json['has_own'] == true,
        chapters = _list(
            json['chapters'], (c) => (title: c['title'] as String? ?? '', start: _double(c['startTime']) ?? 0));

  bool get running => status == 'running';
}

/// What was said in an episode up to where the user left it.
class EpisodeRecap {
  /// As for [EpisodeSummary].
  final String status;
  final String? stage, error, earlier, recent;
  final List<({String text, double? start})> moments;

  const EpisodeRecap.running()
      : status = 'running',
        stage = null,
        error = null,
        earlier = null,
        recent = null,
        moments = const [];

  EpisodeRecap.fromJson(Map<String, dynamic> json)
      : status = json['status'] as String? ?? 'none',
        stage = json['stage'] as String?,
        error = json['error'] as String?,
        earlier = json['earlier'] as String?,
        recent = json['recent'] as String?,
        moments = _list(json['moments'], (p) => (text: p['text'] as String? ?? '', start: _double(p['start'])));

  bool get running => status == 'running';
}

/// `mode` is `off`, `ask` or `auto`; `days` how long a break has to be.
typedef RecapSettings = ({String mode, int days});

class CatchUpEpisode {
  final AskEpisode episode;
  final EpisodeSummary summary;

  CatchUpEpisode.fromJson(Map<String, dynamic> json)
      : episode = AskEpisode.fromJson(json['episode'] as Map<String, dynamic>),
        summary = EpisodeSummary.fromJson(json['summary'] as Map<String, dynamic>);
}

class AskService {
  AskService._();
  static final AskService instance = AskService._();

  /// Off until the server says otherwise.
  final ValueNotifier<AskFeature> feature = ValueNotifier(const AskFeature());

  String? _server, _apiKey;

  /// Sign in to [server] (or out, with nulls) and look whether the feature is there.
  Future<void> signIn(String? server, String? apiKey) {
    if (server != _server || apiKey != _apiKey) feature.value = const AskFeature();
    _server = server;
    _apiKey = apiKey;
    return refresh();
  }

  /// Ask the server again. Without an answer, what's known stays.
  Future<void> refresh() async {
    final server = _server, key = _apiKey;
    if (server == null || server.isEmpty || key == null || key.isEmpty) {
      feature.value = const AskFeature();
      return;
    }
    try {
      final response = await http
          .get(Uri.parse('$server/api/data/ai_status'), headers: {'Api-Key': key})
          .timeout(const Duration(seconds: 15));
      if (server != _server || key != _apiKey) return;
      final status = response.statusCode == 200 ? jsonDecode(response.body) as Map<String, dynamic> : const {};
      feature.value = AskFeature(ready: status['ask_ready'] == true, remote: status['ask_remote'] == true);
    } catch (_) {
      // Offline, most likely.
    }
  }

  /// AI can be turned off at any time, and what's on screen should go with it.
  void checkIfShowing() {
    if (feature.value.ready) unawaited(refresh());
  }

  Future<Map<String, dynamic>> _send(String method, String path, [Map<String, Object?>? body]) async {
    final server = _server, key = _apiKey;
    if (server == null || key == null) throw const AskException();
    final request = http.Request(method, Uri.parse('$server/api/data/ask$path'))..headers['Api-Key'] = key;
    if (body != null) {
      request.headers['Content-Type'] = 'application/json';
      request.body = jsonEncode(body);
    }
    final http.Response response;
    try {
      response = await http.Response.fromStream(await request.send().timeout(const Duration(seconds: 30)));
    } catch (_) {
      throw const AskException();
    }
    if (response.statusCode == 200) return jsonDecode(utf8.decode(response.bodyBytes)) as Map<String, dynamic>;
    if (response.statusCode == 503 || response.statusCode == 405) {
      feature.value = const AskFeature();
      throw const AskException(gone: true);
    }
    String? message;
    try {
      message = (jsonDecode(response.body) as Map<String, dynamic>)['message'] as String?;
    } catch (_) {}
    throw AskException(notFound: response.statusCode == 404, message: response.statusCode == 404 ? null : message);
  }

  Future<AskQuestion> ask(String question, {int? podcastId, int? episodeId, int? threadId}) async {
    final started = await _send('POST', '', {
      'question': question,
      'podcast_id': podcastId,
      'episode_id': episodeId,
      'thread_id': threadId,
    });
    return AskQuestion.started(
      id: started['ask_id'] as int,
      threadId: started['thread_id'] as int,
      question: question,
      podcastId: podcastId,
      episodeId: episodeId,
    );
  }

  Future<AskQuestion> question(int id) async => AskQuestion.fromJson(await _send('GET', '/$id'));

  Future<List<AskThread>> threads() async =>
      _list((await _send('GET', '/threads?limit=30'))['threads'], AskThread.fromJson);

  Future<List<AskQuestion>> thread(int id) async =>
      _list((await _send('GET', '/threads/$id'))['questions'], AskQuestion.fromJson);

  /// Delete one conversation, or all of them.
  Future<void> deleteThreads([int? id]) => _send('DELETE', id == null ? '/threads' : '/threads/$id');

  Future<EpisodeSummary> summary(int episodeId) async =>
      EpisodeSummary.fromJson(await _send('GET', '/summary?episode_id=$episodeId'));

  Future<EpisodeSummary> summarise(int episodeId) async =>
      EpisodeSummary.fromJson(await _send('POST', '/summary', {'episode_id': episodeId}));

  Future<EpisodeChapters> chapters(int episodeId) async =>
      EpisodeChapters.fromJson(await _send('GET', '/chapters?episode_id=$episodeId'));

  /// [again] replaces the ones made before.
  Future<EpisodeChapters> makeChapters(int episodeId, {bool again = false}) async =>
      EpisodeChapters.fromJson(await _send('POST', '/chapters', {'episode_id': episodeId, 'again': again}));

  /// Whether to offer a recap of an episode the user goes on with. Ask before reporting progress:
  /// that ends the break.
  Future<({bool offer, String mode, int days})> recapOffer(int episodeId, int position) async {
    final json = await _send('GET', '/recap_offer?episode_id=$episodeId&position=$position');
    return (offer: json['offer'] == true, mode: json['mode'] as String? ?? 'ask', days: json['days'] as int? ?? 0);
  }

  Future<EpisodeRecap> recap(int episodeId, int position) async =>
      EpisodeRecap.fromJson(await _send('GET', '/recap?episode_id=$episodeId&position=$position'));

  Future<EpisodeRecap> makeRecap(int episodeId, int position) async =>
      EpisodeRecap.fromJson(await _send('POST', '/recap', {'episode_id': episodeId, 'position': position}));

  static RecapSettings _recapSettings(Map<String, dynamic> json) =>
      (mode: json['mode'] as String? ?? 'ask', days: json['after_days'] as int? ?? 3);

  Future<RecapSettings> recapSettings() async => _recapSettings(await _send('GET', '/recap_settings'));

  /// What's left out stays as it is. Returns the settings as stored.
  Future<RecapSettings> setRecapSettings({String? mode, int? days}) async => _recapSettings(await _send(
      'POST', '/recap_settings', {if (mode != null) 'mode': mode, if (days != null) 'after_days': days}));

  Future<List<CatchUpEpisode>> catchUp(int podcastId) async =>
      _list((await _send('GET', '/catch_up?podcast_id=$podcastId'))['episodes'], CatchUpEpisode.fromJson);

  Future<List<CatchUpEpisode>> startCatchUp(int podcastId) async =>
      _list((await _send('POST', '/catch_up', {'podcast_id': podcastId}))['episodes'], CatchUpEpisode.fromJson);
}
