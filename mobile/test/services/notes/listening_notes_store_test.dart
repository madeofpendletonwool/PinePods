// Listening notes: kept on the device until the server has them, sent once whatever the
// connection does, and only by the account that made them.

import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';
import 'package:http/http.dart' as http;
import 'package:http/testing.dart';
import 'package:mocktail/mocktail.dart';
import 'package:pinepods_mobile/entities/listening_note.dart';
import 'package:pinepods_mobile/entities/pending_action.dart';
import 'package:pinepods_mobile/repository/sembast/sembast_repository.dart';
import 'package:pinepods_mobile/services/notes/listening_notes_store.dart';
import 'package:pinepods_mobile/services/offline/offline_action_queue.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/services/settings/settings_service.dart';

import '../../support/in_memory_repository.dart';

class MockSettingsService extends Mock implements SettingsService {}

/// A server that stores notes by client id, as the real one does.
class FakeServer {
  final Map<String, Map<String, dynamic>> notes = {};
  final List<String> calls = [];
  bool online = true;
  bool clips = false;

  /// Store the next note but lose the answer.
  bool loseNextAnswer = false;
  int? refuseWith;
  String refusal = '{"message": "Episode or podcast not found"}';

  /// Runs while a POST is being answered.
  Future<void> Function()? duringPost;

  Map<String, dynamic>? byId(int id) {
    for (final n in notes.values) {
      if (n['note_id'] == id) return n;
    }
    return null;
  }

  Future<http.Response> handle(http.Request request) async {
    if (!online) throw http.ClientException('No route to host');
    calls.add('${request.method} ${request.url.path}');
    if (!request.url.path.contains('/notes')) return http.Response('{}', 200);
    if (refuseWith != null) return http.Response(refusal, refuseWith!);
    final body = request.body.isEmpty ? const {} : jsonDecode(request.body) as Map<String, dynamic>;
    switch (request.method) {
      case 'POST':
        final stored = notes.putIfAbsent(
          body['client_id'] as String,
          () => {
            ...body.cast<String, dynamic>(),
            'note_id': notes.length + 1,
            'item': body['podcast_id'] != null ? 'podcast' : body['is_youtube'] == true ? 'video' : 'episode',
          },
        );
        final answer = jsonEncode(stored);
        final during = duringPost;
        duringPost = null;
        await during?.call();
        if (loseNextAnswer) {
          loseNextAnswer = false;
          throw http.ClientException('Connection closed');
        }
        return http.Response(answer, 200);
      case 'PUT':
        final note = byId(int.parse(request.url.pathSegments.last))!;
        note.addAll({'start': body['start'], 'end': body['end'], 'text': body['text']});
        return http.Response(jsonEncode(note), 200);
      case 'DELETE':
        final id = int.parse(request.url.pathSegments.last);
        notes.removeWhere((_, n) => n['note_id'] == id);
        return http.Response('{}', 200);
      default:
        return http.Response(jsonEncode({'notes': notes.values.toList(), 'total': notes.length, if (clips) 'clips': true}), 200);
    }
  }
}

void main() {
  late SembastRepository repository;
  late MockSettingsService settings;
  late FakeServer server;
  late OfflineActionQueue queue;
  late ListeningNotesStore store;
  const target = NoteTarget.episode(11);

  ListeningNote mark(String id, {double start = 65, String text = ''}) => ListeningNote(
      clientId: id, item: NoteItem.episode, episodeId: 11, podcastId: 3, start: start, text: text, episodeTitle: 'Ep');

  Future<List<PendingAction>> waiting() => repository.getPendingActions();

  /// Let the send that adding starts finish: a flush asked for meanwhile returns at once.
  Future<void> settle() async {
    for (var i = 0; i < 5; i++) {
      await pumpEventQueue();
      await Future<void>.delayed(const Duration(milliseconds: 5));
    }
  }

  void signIn({String host = 'https://pods.example.com', int userId = 42}) {
    when(() => settings.pinepodsServer).thenReturn(host);
    when(() => settings.pinepodsApiKey).thenReturn('key');
    when(() => settings.pinepodsUserId).thenReturn(userId);
  }

  setUp(() {
    repository = newInMemoryRepository();
    settings = MockSettingsService();
    server = FakeServer();
    final service = PinepodsService(client: MockClient(server.handle));
    queue = OfflineActionQueue(repository: repository, pinepodsService: service, settingsService: settings);
    store = ListeningNotesStore(queue: () => queue, service: () => service);
    signIn();
  });

  test('online, a mark reaches the server with when and where it was made', () async {
    await store.add(mark('a', start: 65.3));
    await settle();

    final stored = server.notes['a']!;
    expect([stored['episode_id'], stored['start'], stored['end'], stored['is_youtube']], [11, 65.3, null, false]);
    expect(stored['created_at'], closeTo(DateTime.now().millisecondsSinceEpoch / 1000, 60));
    expect(stored.containsKey('server'), isFalse, reason: 'bookkeeping stays on the device');
    expect(await waiting(), isEmpty);
    expect(store.on(target).single.pending, isFalse);
  });

  test('offline, marks show at once, survive many failed tries and are sent once back online', () async {
    server.online = false;
    for (var i = 0; i < 12; i++) {
      await store.add(mark('n$i', start: i * 10));
      await settle();
    }
    expect(store.on(target), hasLength(12));
    expect(store.on(target).every((n) => n.pending), isTrue);

    server.online = true;
    await queue.flush();
    await settle();

    expect(server.notes, hasLength(12));
    expect(await waiting(), isEmpty);
    expect(store.on(target).map((n) => n.start), [for (var i = 0; i < 12; i++) i * 10]);
    expect(store.on(target).any((n) => n.pending), isFalse);
  });

  test('a lost answer does not make a second note', () async {
    server.loseNextAnswer = true;
    await store.add(mark('a'));
    await settle();
    expect(await waiting(), hasLength(1));

    await queue.flush();

    expect(server.notes, hasLength(1));
    expect(await waiting(), isEmpty);
  });

  test('edits before and during sending all arrive', () async {
    server.online = false;
    final note = mark('a');
    await store.add(note);
    await store.update(note, start: 65, text: 'first');
    server.online = true;
    server.duringPost = () => store.update(note, start: 65, end: 90, text: 'second');
    await queue.flush();
    await settle();

    expect([server.notes['a']!['text'], server.notes['a']!['end']], ['second', 90]);
    expect(await waiting(), isEmpty);
    expect(store.on(target).single.text, 'second');
  });

  test('an edit after a lost answer replaces what the server kept', () async {
    server.loseNextAnswer = true;
    final note = mark('a');
    await store.add(note);
    await settle();
    await store.update(note, start: 70, text: 'better');
    await settle();

    expect([server.notes['a']!['text'], server.notes['a']!['start']], ['better', 70]);
    expect(await waiting(), isEmpty);
  });

  test('an editor opened on a waiting note can still save and delete once it was sent', () async {
    final note = mark('a');
    await store.add(note);
    await settle();
    await store.update(note, start: 65, text: 'words');
    expect(server.notes['a']!['text'], 'words');

    await store.delete(note);
    expect(server.notes, isEmpty);
    expect(store.on(target), isEmpty);
  });

  test('deleting a note the server never saw sends nothing', () async {
    server.online = false;
    // Signed out while adding, so no try is made.
    when(() => settings.pinepodsApiKey).thenReturn(null);
    await queue.addNote(mark('a'));
    await settle();
    expect(await queue.deletePendingNote('a'), isTrue);
    expect(await waiting(), isEmpty);
  });

  test('deleting after a lost answer deletes it on the server too', () async {
    server.loseNextAnswer = true;
    final note = mark('a');
    await store.add(note);
    await settle();
    expect(server.notes, hasLength(1));

    await store.delete(note);
    expect(store.on(target), isEmpty);
    await queue.flush();
    expect(server.notes, isEmpty);
    expect(await waiting(), isEmpty);
  });

  test('a note waits for the account that made it', () async {
    server.online = false;
    await store.add(mark('a'));
    await settle();
    server.online = true;

    signIn(userId: 7);
    await queue.flush();
    await store.load(target);
    expect(server.notes, isEmpty);
    expect(store.on(target), isEmpty, reason: 'nor is it shown to someone else');

    signIn(host: 'https://other.example.com');
    await queue.flush();
    expect(server.notes, isEmpty);

    signIn();
    await queue.flush();
    expect(server.notes, hasLength(1));
  });

  test('a server without notes keeps them waiting and hides the feature', () async {
    server.refuseWith = 404;
    server.refusal = '';
    await store.add(mark('a'));
    await settle();
    for (var i = 0; i < 10; i++) {
      await queue.flush();
    }
    await store.load(target);
    expect(await waiting(), hasLength(1));
    expect(store.unsupported, isTrue);

    server.refuseWith = null;
    await queue.flush();
    await store.load(target);
    expect(server.notes, hasLength(1));
    expect(store.unsupported, isFalse);
  });

  test('a note the server refuses is given up on and holds nothing else up', () async {
    server.refuseWith = 404;
    await store.add(mark('a'));
    await settle();
    await queue.enqueueSimple(PendingActionType.saveEpisode, 11, 42, false);
    await settle();
    expect(server.calls.where((c) => c.contains('save_episode')), hasLength(1));
    for (var i = 0; i < 10; i++) {
      await queue.flush();
    }
    expect(await waiting(), isEmpty);
  });

  test('videos and podcasts are told apart from episodes with the same id', () async {
    await store.add(const ListeningNote(clientId: 'v', item: NoteItem.video, episodeId: 11, start: 1));
    await store.add(const ListeningNote(clientId: 'p', item: NoteItem.podcast, podcastId: 11, text: 'all of it'));
    await settle();
    expect(server.notes['v']!['is_youtube'], isTrue);
    expect([server.notes['p']!['podcast_id'], server.notes['p']!['episode_id']], [11, null]);
    expect(store.on(target), isEmpty);
    expect(store.on(const NoteTarget.episode(11, isYoutube: true)), hasLength(1));
    expect(store.on(const NoteTarget.podcast(11)).single.text, 'all of it');
  });

  test('a clip goes straight to the server and is refused aloud', () async {
    const draft = ListeningNote(clientId: 'c', item: NoteItem.episode, episodeId: 11, start: 40, end: 70);
    final clip = await store.addClip(draft, snap: true);
    expect([server.notes['c']!['clip'], server.notes['c']!['snap'], server.notes['c']!['end']], [true, true, 70]);
    expect(store.on(target).single.id, clip.id);

    server.online = false;
    await expectLater(store.addClip(draft), throwsA(isA<http.ClientException>()));
    expect(await waiting(), isEmpty, reason: 'keeping it is up to whoever made it');
  });

  test('loading tells an unreachable server from one that answered', () async {
    server.clips = true;
    server.online = false;
    expect(await store.load(target), isFalse);
    expect(store.clips, isFalse);
    server.online = true;
    expect(await store.load(target), isTrue);
    expect(store.clips, isTrue);
    server.refuseWith = 404;
    server.refusal = '';
    expect(await store.load(target), isTrue, reason: 'an older server has answered');
  });

  test('clips are only offered once the server says it has them', () async {
    await store.load(target);
    expect(store.clips, isFalse);
    server.clips = true;
    await store.load(target);
    expect(store.clips, isTrue);
    signIn(host: 'https://old.example.com');
    server.clips = false;
    await store.load(target);
    expect(store.clips, isFalse);
  });

  test('client ids are long, random and plain', () {
    final ids = {for (var i = 0; i < 50; i++) ListeningNotesStore.newClientId()};
    expect(ids, hasLength(50));
    expect(ids.every(RegExp(r'^[0-9a-f]{32}$').hasMatch), isTrue);
  });
}
