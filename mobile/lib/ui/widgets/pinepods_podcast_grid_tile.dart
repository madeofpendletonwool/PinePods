// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'package:pinepods_mobile/entities/podcast.dart';
import 'package:pinepods_mobile/entities/pinepods_search.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/ui/pinepods/podcast_details.dart';
import 'package:pinepods_mobile/ui/widgets/new_episodes_badge.dart';
import 'package:pinepods_mobile/ui/widgets/tile_image.dart';
import 'package:flutter/material.dart';

class PinepodsPodcastGridTile extends StatelessWidget {
  final Podcast podcast;

  /// Called when the user comes back from the podcast's page.
  final VoidCallback? onReturn;

  const PinepodsPodcastGridTile({
    super.key,
    required this.podcast,
    this.onReturn,
  });

  UnifiedPinepodsPodcast _convertToUnifiedPodcast() {
    return UnifiedPinepodsPodcast(
      id: podcast.id ?? 0,
      indexId: 0, // Default value for subscribed podcasts
      title: podcast.title,
      url: podcast.url,
      originalUrl: podcast.url,
      link: podcast.link ?? '',
      description: podcast.description ?? '',
      author: podcast.copyright ?? '',
      ownerName: podcast.copyright ?? '',
      image: podcast.imageUrl ?? '',
      artwork: podcast.imageUrl ?? '',
      lastUpdateTime: 0, // Default value
      categories: null,
      explicit: false, // Default value
      episodeCount: podcast.episodes.length, // Use actual episode count
    );
  }

  @override
  Widget build(BuildContext context) {
    final newCount = podcast.newCount ?? 0;
    return GestureDetector(
      onTap: () {
        final unifiedPodcast = _convertToUnifiedPodcast();
        Navigator.push(
          context,
          MaterialPageRoute<void>(
            settings: const RouteSettings(name: 'pinepods_podcast_details'),
            builder: (context) => PinepodsPodcastDetails(
              podcast: unifiedPodcast,
              isFollowing: true, // These are subscribed podcasts
            ),
          ),
        ).then((_) => onReturn?.call());
      },
      child: Semantics(
        label: newCount > 0 ? '${podcast.title}, ${L.of(context)!.new_episodes_count(newCount)}' : podcast.title,
        child: GridTile(
          child: Stack(
            fit: StackFit.expand,
            children: [
              KeyedSubtree(
                key: Key('tilehero${podcast.imageUrl}:${podcast.link}'),
                child: TileImage(
                  url: podcast.imageUrl!,
                  size: 18.0,
                ),
              ),
              if (newCount > 0)
                PositionedDirectional(
                  top: 4,
                  end: 4,
                  child: ExcludeSemantics(child: NewEpisodesBadge(count: newCount)),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

class PinepodsPodcastTitledGridTile extends StatelessWidget {
  final Podcast podcast;

  const PinepodsPodcastTitledGridTile({
    super.key,
    required this.podcast,
  });

  UnifiedPinepodsPodcast _convertToUnifiedPodcast() {
    return UnifiedPinepodsPodcast(
      id: podcast.id ?? 0,
      indexId: 0, // Default value for subscribed podcasts
      title: podcast.title,
      url: podcast.url,
      originalUrl: podcast.url,
      link: podcast.link ?? '',
      description: podcast.description ?? '',
      author: podcast.copyright ?? '',
      ownerName: podcast.copyright ?? '',
      image: podcast.imageUrl ?? '',
      artwork: podcast.imageUrl ?? '',
      lastUpdateTime: 0, // Default value
      categories: null,
      explicit: false, // Default value
      episodeCount: podcast.episodes.length, // Use actual episode count
    );
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);

    return GestureDetector(
      onTap: () {
        final unifiedPodcast = _convertToUnifiedPodcast();
        Navigator.push(
          context,
          MaterialPageRoute<void>(
            settings: const RouteSettings(name: 'pinepods_podcast_details'),
            builder: (context) => PinepodsPodcastDetails(
              podcast: unifiedPodcast,
              isFollowing: true, // These are subscribed podcasts
            ),
          ),
        );
      },
      child: GridTile(
        child: KeyedSubtree(
          key: Key('tilehero${podcast.imageUrl}:${podcast.link}'),
          child: Column(
            children: [
              TileImage(
                url: podcast.imageUrl!,
                size: 128.0,
              ),
              Padding(
                padding: const EdgeInsets.only(
                  top: 4.0,
                ),
                child: Text(
                  podcast.title,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  textAlign: TextAlign.center,
                  style: theme.textTheme.titleSmall,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}