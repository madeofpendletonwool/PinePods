// lib/ui/pinepods/related.dart
// What else is about the same: moments under a transcript search that don't have its words, and
// episodes like the one that's open. Nothing shows where the server has no index of meanings.
import 'package:flutter/material.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/ask/ask_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/ask.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:pinepods_mobile/ui/widgets/transcript_hit_card.dart';

/// Loads a list for [of] and builds nothing until there is something in it.
class _Found<K, T> extends StatefulWidget {
  final K of;
  final Future<List<T>> Function(K of) load;
  final Widget Function(BuildContext context, List<T> found) builder;

  const _Found({required this.of, required this.load, required this.builder});

  @override
  State<_Found<K, T>> createState() => _FoundState<K, T>();
}

class _FoundState<K, T> extends State<_Found<K, T>> {
  List<T> _found = const [];

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(_Found<K, T> old) {
    super.didUpdateWidget(old);
    if (old.of != widget.of) {
      _found = const [];
      _load();
    }
  }

  Future<void> _load() async {
    final of = widget.of;
    final found = await widget.load(of);
    if (mounted && of == widget.of) setState(() => _found = found);
  }

  @override
  Widget build(BuildContext context) => _found.isEmpty ? const SizedBox.shrink() : widget.builder(context, _found);
}

class RelatedMomentsSection extends StatelessWidget {
  final PinepodsService service;

  /// The search the moments are related to.
  final String query;
  final void Function(AskEpisode episode, double seconds) onPlayFrom;

  const RelatedMomentsSection({super.key, required this.service, required this.query, required this.onPlayFrom});

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context), l = L.of(context)!;
    final muted = theme.hintColor;
    Widget card(RelatedMoment m) => Container(
          margin: const EdgeInsets.fromLTRB(16, 0, 16, 10),
          padding: const EdgeInsets.all(12),
          decoration: BoxDecoration(color: softFill(theme), borderRadius: BorderRadius.circular(16)),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              AskEpisodeHead(m.episode),
              const SizedBox(height: 10),
              Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  if (m.start case final double start)
                    MomentButton(
                      label: formatTranscriptTime(start),
                      accent: theme.colorScheme.primary,
                      onTap: () => onPlayFrom(m.episode, start),
                    )
                  else
                    Icon(PhosphorIconsRegular.quotes, size: 16, color: muted),
                  const SizedBox(width: 10),
                  Expanded(
                    child: Text(m.text,
                        maxLines: 5,
                        overflow: TextOverflow.ellipsis,
                        style: theme.textTheme.bodyMedium!.copyWith(height: 1.4)),
                  ),
                ],
              ),
            ],
          ),
        );
    return _Found<String, RelatedMoment>(
      of: query,
      load: service.getRelatedMoments,
      builder: (context, moments) => Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SoftSectionHeader(
            title: l.related_moments,
            padding: const EdgeInsets.fromLTRB(16, 12, 16, 4),
            trailing: [Icon(PhosphorIconsRegular.sparkle, size: 18, color: muted)],
          ),
          Padding(
            padding: const EdgeInsets.fromLTRB(16, 0, 16, 10),
            child: Text(l.related_moments_description, style: theme.textTheme.bodySmall!.copyWith(color: muted)),
          ),
          for (final m in moments) card(m),
        ],
      ),
    );
  }
}

/// On the episode page.
class SimilarEpisodesSection extends StatelessWidget {
  final PinepodsService service;
  final int episodeId;

  const SimilarEpisodesSection({super.key, required this.service, required this.episodeId});

  @override
  Widget build(BuildContext context) => _Found<int, AskEpisode>(
        of: episodeId,
        load: service.getSimilarEpisodes,
        builder: (context, episodes) => Padding(
          padding: const EdgeInsets.only(top: 24),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(L.of(context)!.more_like_this,
                  style: Theme.of(context).textTheme.titleMedium!.copyWith(fontWeight: FontWeight.bold)),
              const SizedBox(height: 8),
              for (final e in episodes) Padding(padding: const EdgeInsets.symmetric(vertical: 6), child: AskEpisodeHead(e)),
            ],
          ),
        ),
      );
}
