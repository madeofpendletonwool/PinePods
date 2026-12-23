import 'dart:async';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:pinepods_mobile/entities/listening_note.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/offline/offline_action_queue.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';

/// The user's listening notes, shared by the player, the episode and podcast pages and the page
/// that lists them all. New ones go through the offline queue, so they show up at once and reach
/// the server when it can be reached.
class ListeningNotesStore extends ChangeNotifier {
  ListeningNotesStore({OfflineActionQueue? Function()? queue, PinepodsService? Function()? service})
      : _queueOf = queue ?? (() => GlobalServices.offlineActionQueue),
        _serviceOf = service ?? (() => GlobalServices.pinepodsService);

  static final ListeningNotesStore instance = ListeningNotesStore();

  final OfflineActionQueue? Function() _queueOf;
  final PinepodsService? Function() _serviceOf;

  /// The server and user everything below belongs to.
  (String?, int?)? _account;
  final Map<NoteTarget, List<ListeningNote>> _stored = {};
  List<ListeningNote> _pending = const [];
  OfflineActionQueue? _listeningTo;
  StreamSubscription<ListeningNote>? _sentSub;

  /// The server predates listening notes.
  bool get unsupported => _unsupported;
  bool _unsupported = false;

  /// Goes up whenever a note is added, changed, sent or deleted.
  int get revision => _revision;
  int _revision = 0;

  static String newClientId() {
    final random = Random.secure();
    return [for (var i = 0; i < 16; i++) random.nextInt(256).toRadixString(16).padLeft(2, '0')].join();
  }

  /// The services, signed in, after dropping what another account left; null when signed out.
  (OfflineActionQueue, PinepodsService)? _connect() {
    final queue = _queueOf(), service = _serviceOf();
    if (queue == null || service == null) return null;
    final settings = queue.settingsService;
    final server = settings.pinepodsServer, apiKey = settings.pinepodsApiKey, userId = settings.pinepodsUserId;
    if (_account != (server, userId)) {
      _account = (server, userId);
      _stored.clear();
      _pending = const [];
      _unsupported = false;
    }
    if (server == null || apiKey == null || userId == null) return null;
    service.setCredentials(server, apiKey);
    if (_listeningTo != queue) {
      _listeningTo = queue;
      _sentSub?.cancel();
      _sentSub = queue.noteSent.listen((note) {
        final target = note.target;
        _changed(target == null ? null : [..._without(target, note.clientId), note], target);
      });
    }
    return (queue, service);
  }

  List<ListeningNote> _without(NoteTarget target, String clientId) =>
      [for (final n in _stored[target] ?? const <ListeningNote>[]) if (n.clientId != clientId) n];

  Future<void> _changed(List<ListeningNote>? notes, NoteTarget? target) async {
    if (notes != null && target != null) _stored[target] = notes;
    _pending = await _listeningTo?.pendingNotes() ?? const [];
    _revision++;
    notifyListeners();
  }

  /// The notes on [target]: about the whole of it first, then by time.
  List<ListeningNote> on(NoteTarget target) {
    final waiting = {for (final n in _pending) if (n.target == target) n.clientId: n};
    return [
      for (final n in _stored[target] ?? const <ListeningNote>[]) if (!waiting.containsKey(n.clientId)) n,
      ...waiting.values,
    ]..sort((a, b) => (a.start ?? -1).compareTo(b.start ?? -1));
  }

  /// Notes still to be sent that match [search].
  List<ListeningNote> pendingMatching(String search) => [for (final n in _pending) if (n.matches(search)) n];

  /// Fetch [target]'s notes. Those already known stay when the server can't be reached.
  Future<void> load(NoteTarget target) async {
    final services = _connect();
    if (services == null || target.id <= 0) return;
    final account = _account;
    _pending = await services.$1.pendingNotes();
    notifyListeners();
    try {
      final page = await services.$2.getNotes(target: target, limit: 500);
      if (account != _account) return;
      _unsupported = false;
      _stored[target] = page.notes;
    } on NotesException catch (e) {
      if (account == _account && e.unsupported) _unsupported = true;
    } catch (_) {
      // Offline: notes are an extra on every page that shows them.
    }
    notifyListeners();
  }

  /// A page of every note the server has, with the unsent ones read again alongside.
  Future<NotesPage> search(String text, {int limit = 100, int offset = 0}) async {
    final services = _connect();
    if (services == null) return const NotesPage(notes: [], total: 0);
    _pending = await services.$1.pendingNotes();
    return services.$2.getNotes(search: text, limit: limit, offset: offset);
  }

  /// Add a note. It's kept on the device until the server has it.
  Future<void> add(ListeningNote note) async {
    final services = _connect();
    if (services == null) throw StateError('Not signed in');
    await services.$1.addNote(note);
    await _changed(null, null);
  }

  /// The server's version of a note that was waiting when [note] was read.
  ListeningNote? _sent(ListeningNote note) => note.pending ? _listeningTo?.sentNotes[note.clientId] : note;

  /// Replace a note's times and text, whether or not it has been sent yet.
  Future<void> update(ListeningNote note, {double? start, double? end, required String text}) async {
    final services = _connect();
    if (services == null) throw StateError('Not signed in');
    if (note.pending &&
        await services.$1.editPendingNote(note.clientId, start: start, end: end, text: text)) {
      return _changed(null, null);
    }
    final id = _sent(note)?.id;
    if (id == null) throw const NotesException(404, null);
    final saved = await services.$2.updateNote(id, start: start, end: end, text: text);
    final target = saved.target;
    await _changed(target == null ? null : [..._without(target, saved.clientId), saved], target);
  }

  Future<void> delete(ListeningNote note) async {
    final services = _connect();
    if (services == null) throw StateError('Not signed in');
    if (!note.pending || !await services.$1.deletePendingNote(note.clientId)) {
      final id = _sent(note)?.id;
      if (id != null) await services.$2.deleteNote(id);
    }
    final target = note.target;
    await _changed(target == null ? null : _without(target, note.clientId), target);
  }

  @override
  void dispose() {
    _sentSub?.cancel();
    super.dispose();
  }
}
