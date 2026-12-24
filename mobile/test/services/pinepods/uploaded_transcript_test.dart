// Transcripts a user uploads for an episode, and the queued-only mode of automatic transcription.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';

void main() {
  PinepodsService serviceWith(Future<http.Response> Function(http.Request) handler) {
    return PinepodsService(client: MockClient(handler))..setCredentials('https://pods.example.com', 'key-1');
  }

  const generated = {'source': 'generated', 'status': 'complete', 'segments': '[{"start":0,"end":1,"text":"ai"}]'};
  const timed = {
    'source': 'upload',
    'status': 'complete',
    'full_text': 'Café',
    'segments': '[{"start":1.5,"end":3,"text":"Café"}]',
  };
  http.Response json(Object body, [int status = 200]) => http.Response.bytes(utf8.encode(jsonEncode(body)), status);

  test('reads both transcripts, and follows the uploaded one', () async {
    final service = serviceWith((_) async => json({'transcript': generated, 'uploaded': timed}));
    final both = await service.getEpisodeTranscripts(7, 3);
    expect(both.canUpload, isTrue);
    expect(both.generated!.cues.single.text, 'ai');
    expect(both.cues.single.text, 'Café');
    expect(both.cues.single.start, 1.5);
  });

  test('an upload without times leaves the generated one to follow', () {
    final both = EpisodeTranscripts.fromJson({
      'transcript': generated,
      'uploaded': {'source': 'upload', 'status': 'complete', 'full_text': 'words', 'segments': null},
    });
    expect(both.cues.single.text, 'ai');
  });

  test('older servers cannot store one', () async {
    final old = await serviceWith((_) async => json({'transcript': null})).getEpisodeTranscripts(7, 3);
    expect(old.canUpload, isFalse);
    expect(old.uploaded, isNull);
    final none = await serviceWith((_) async => json({'transcript': null, 'uploaded': null})).getEpisodeTranscripts(7, 3);
    expect(none.canUpload, isTrue);
    expect((await serviceWith((_) async => json({}, 500)).getEpisodeTranscripts(7, 3)).canUpload, isFalse);
  });

  test('sends the file as a form', () async {
    late http.Request sent;
    final service = serviceWith((request) async {
      sent = request;
      return json(timed);
    });
    final stored = await service.uploadTranscript(7, 3, 'talk.srt', utf8.encode('the file'));
    expect(stored.fullText, 'Café');
    expect(sent.method, 'POST');
    expect(sent.url.toString(), 'https://pods.example.com/api/data/uploaded_transcript');
    expect(sent.headers['Api-Key'], 'key-1');
    expect(sent.headers['content-type'], startsWith('multipart/form-data'));
    for (final part in ['name="episode_id"', 'name="user_id"', 'name="file"; filename="talk.srt"', 'the file']) {
      expect(sent.body, contains(part));
    }
  });

  test('a refused file says why', () async {
    final service = serviceWith((_) async => json({'message': 'Bad request: This file is empty.'}, 400));
    await expectLater(
      service.uploadTranscript(7, 3, 'a.txt', const []),
      throwsA(isA<TranscriptRefused>().having((e) => e.toString(), 'reason', 'This file is empty.')),
    );
  });

  test('removes it', () async {
    late http.Request sent;
    await serviceWith((request) async {
      sent = request;
      return json({'removed': true});
    }).removeUploadedTranscript(7, 3);
    expect(sent.method, 'DELETE');
    expect(sent.url.query, 'episode_id=7&user_id=3');
  });

  test('older servers do not know the queued-only mode', () async {
    expect(await serviceWith((_) async => json({'enabled': true})).getAutoQueuedOnly(3, 5), isNull);
    expect(await serviceWith((_) async => json({'enabled': true, 'queued_only': true})).getAutoQueuedOnly(3, 5), isTrue);
  });
}
