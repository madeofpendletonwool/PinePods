// lib/ui/pinepods/in_inbox.dart
// Putting episodes in the inbox by hand and taking them out, wherever episodes are offered.
import 'package:flutter/foundation.dart';
import 'package:flutter/material.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/pinepods/collection_sheets.dart' show collectionsClient;
import 'package:pinepods_mobile/ui/pinepods/hidden_episodes.dart';
import 'package:pinepods_mobile/ui/pinepods/labels.dart';
import 'package:provider/provider.dart';

/// Tells the inbox page that episodes were added or taken out somewhere else.
class InboxChanges extends ChangeNotifier {
  InboxChanges._();
  static final InboxChanges instance = InboxChanges._();
  void _changed() => notifyListeners();
}

/// Put episodes in the inbox or take them out, with a snack bar. [wereHidden]: adding a hidden
/// episode brings it back to the lists. Returns whether the server agreed.
Future<bool> setInInbox(BuildContext context, List<EpisodeKey> episodes, bool add, {bool wereHidden = false}) async {
  final client = collectionsClient(context);
  if (client == null || episodes.isEmpty) return false;
  return changeInbox(client.$1, ScaffoldMessenger.maybeOf(context), episodes, add, wereHidden: wereHidden);
}

@visibleForTesting
Future<bool> changeInbox(PinepodsService service, ScaffoldMessengerState? messenger, List<EpisodeKey> episodes, bool add,
    {bool wereHidden = false}) async {
  messenger?.hideCurrentSnackBar();
  try {
    await (add ? service.addToInbox(episodes) : service.dismissInbox(episodes));
  } catch (e) {
    messenger?.showSnackBar(SnackBar(content: Text(triageError(e)), backgroundColor: Colors.red));
    return false;
  }
  _finish(service);
  if (add && wereHidden) HiddenEpisodes.instance.apply(episodes, false);
  messenger?.showSnackBar(SnackBar(
    content: Text(add ? L.current.inbox_added(episodes.length) : L.current.inbox_removed(episodes.length)),
    duration: const Duration(seconds: 4),
    action: add
        ? null
        : SnackBarAction(
            label: L.current.inbox_undo,
            onPressed: () async {
              try {
                await service.restoreInbox(episodes);
                _finish(service);
              } catch (e) {
                messenger.showSnackBar(SnackBar(content: Text(triageError(e)), backgroundColor: Colors.red));
              }
            },
          ),
  ));
  return true;
}

void _finish(PinepodsService service) {
  LabelStore.instance.refreshInboxCount(service);
  InboxChanges.instance._changed();
}

/// Builds with whether all of [episodes] are in the inbox. Nothing is shown until the server has
/// said so, and never with a server that can't add episodes.
class InInboxBuilder extends StatefulWidget {
  final List<EpisodeKey> episodes;
  final Widget Function(BuildContext context, bool inInbox) builder;

  /// Instead of the signed-in account's.
  final PinepodsService? service;

  const InInboxBuilder({super.key, required this.episodes, required this.builder, this.service});

  @override
  State<InInboxBuilder> createState() => _InInboxBuilderState();
}

class _InInboxBuilderState extends State<InInboxBuilder> {
  bool? _inInbox;
  int _asked = 0;

  @override
  void initState() {
    super.initState();
    _ask();
  }

  @override
  void didUpdateWidget(InInboxBuilder old) {
    super.didUpdateWidget(old);
    if (!setEquals(old.episodes.toSet(), widget.episodes.toSet())) _ask();
  }

  Future<void> _ask() async {
    final asked = ++_asked;
    final episodes = widget.episodes.toSet();
    final PinepodsService? service;
    try {
      service = widget.service ?? collectionsClient(context)?.$1;
    } on ProviderNotFoundException {
      return;
    }
    if (service == null || episodes.isEmpty) return;
    bool? found;
    try {
      found = (await service.inInbox(episodes.toList())).containsAll(episodes);
    } catch (_) {}
    if (mounted && asked == _asked) setState(() => _inInbox = found);
  }

  @override
  Widget build(BuildContext context) {
    final inInbox = _inInbox;
    return inInbox == null ? const SizedBox.shrink() : widget.builder(context, inInbox);
  }
}
