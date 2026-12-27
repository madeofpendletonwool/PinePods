import 'package:flutter/material.dart';
import 'package:pinepods_mobile/entities/podcast.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/widgets/lazy_network_image.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';

/// The podcasts matching [search], titles starting with it first; otherwise in the order given.
List<Podcast> matchingPodcasts(List<Podcast> podcasts, String search) {
  final term = search.trim().toLowerCase();
  if (term.isEmpty) return podcasts;
  final words = term.split(RegExp(r'\s+'));
  final first = <Podcast>[], rest = <Podcast>[];
  for (final p in podcasts) {
    final title = p.title.toLowerCase();
    if (words.every(title.contains)) (title.startsWith(term) ? first : rest).add(p);
  }
  return [...first, ...rest];
}

/// Choose one podcast or all of them. Null when dismissed; a null `podcast` is all of them.
Future<({Podcast? podcast})?> showPodcastPicker(
  BuildContext context, {
  required Future<List<Podcast>> podcasts,
  int? selected,
}) =>
    showModalBottomSheet<({Podcast? podcast})>(
      context: context,
      useRootNavigator: true,
      showDragHandle: true,
      isScrollControlled: true,
      builder: (context) => Padding(
        // Stay above the keyboard.
        padding: EdgeInsets.only(bottom: MediaQuery.viewInsetsOf(context).bottom),
        child: DraggableScrollableSheet(
          expand: false,
          initialChildSize: 0.75,
          maxChildSize: 0.95,
          builder: (context, controller) =>
              _PodcastPicker(podcasts: podcasts, selected: selected, controller: controller),
        ),
      ),
    );

class _PodcastPicker extends StatefulWidget {
  final Future<List<Podcast>> podcasts;
  final int? selected;
  final ScrollController controller;

  const _PodcastPicker({required this.podcasts, required this.selected, required this.controller});

  @override
  State<_PodcastPicker> createState() => _PodcastPickerState();
}

class _PodcastPickerState extends State<_PodcastPicker> {
  String _search = '';

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    return Column(
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 0, 16, 8),
          child: TextField(
            onChanged: (text) => setState(() => _search = text),
            autocorrect: false,
            textInputAction: TextInputAction.search,
            decoration: InputDecoration(
              hintText: l.search_podcasts,
              prefixIcon: const Icon(PhosphorIconsRegular.magnifyingGlass, size: 20),
              filled: true,
              fillColor: softFill(theme),
              contentPadding: const EdgeInsets.symmetric(vertical: 12),
              border: OutlineInputBorder(borderRadius: BorderRadius.circular(16), borderSide: BorderSide.none),
              enabledBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(16), borderSide: BorderSide.none),
              focusedBorder: OutlineInputBorder(borderRadius: BorderRadius.circular(16), borderSide: BorderSide.none),
            ),
          ),
        ),
        Expanded(
          child: FutureBuilder(
            future: widget.podcasts,
            builder: (context, snapshot) {
              final found = matchingPodcasts(snapshot.data ?? const [], _search);
              final loading = snapshot.connectionState != ConnectionState.done;
              final all = _search.trim().isEmpty;
              return ListView(
                controller: widget.controller,
                keyboardDismissBehavior: ScrollViewKeyboardDismissBehavior.onDrag,
                padding: const EdgeInsets.fromLTRB(8, 0, 8, 24),
                children: [
                  if (all)
                    _row(
                      theme,
                      leading: Container(
                        width: 48,
                        height: 48,
                        decoration: BoxDecoration(color: softFill(theme), borderRadius: BorderRadius.circular(10)),
                        child: const Icon(PhosphorIconsRegular.books),
                      ),
                      title: l.ask_all_podcasts,
                      selected: widget.selected == null,
                      podcast: null,
                    ),
                  if (loading)
                    const Padding(padding: EdgeInsets.all(24), child: Center(child: CircularProgressIndicator()))
                  else if (found.isEmpty && !all)
                    Padding(
                      padding: const EdgeInsets.all(32),
                      child: Text(l.no_podcasts_match_query(_search.trim()),
                          textAlign: TextAlign.center, style: TextStyle(color: theme.hintColor)),
                    ),
                  for (final p in found)
                    _row(
                      theme,
                      leading: LazyNetworkImage(
                          imageUrl: p.imageUrl ?? '', width: 48, height: 48, borderRadius: BorderRadius.circular(10)),
                      title: p.title,
                      selected: widget.selected == p.id,
                      podcast: p,
                    ),
                ],
              );
            },
          ),
        ),
      ],
    );
  }

  Widget _row(ThemeData theme,
          {required Widget leading, required String title, required bool selected, required Podcast? podcast}) =>
      ListTile(
        key: ValueKey(podcast?.id),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(14)),
        contentPadding: const EdgeInsets.symmetric(horizontal: 10, vertical: 2),
        leading: leading,
        title: Text(title, maxLines: 2, overflow: TextOverflow.ellipsis),
        selected: selected,
        trailing: selected ? const Icon(PhosphorIconsRegular.check, size: 20) : null,
        onTap: () => Navigator.pop(context, (podcast: podcast)),
      );
}
