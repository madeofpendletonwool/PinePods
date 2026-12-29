// lib/ui/widgets/episode_context_menu.dart
import 'package:flutter/material.dart';
import 'package:pinepods_mobile/entities/pinepods_episode.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/nowplaying/nowplaying_service.dart';
import 'package:pinepods_mobile/ui/podcast/remote_devices_button.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/pinepods/server_features.dart';
import 'package:pinepods_mobile/ui/pinepods/collection_sheets.dart';
import 'package:pinepods_mobile/ui/pinepods/labels.dart';
import 'package:pinepods_mobile/ui/pinepods/hidden_episodes.dart';
import 'package:pinepods_mobile/ui/pinepods/in_inbox.dart';
import 'package:pinepods_mobile/entities/plugin.dart';
import 'package:pinepods_mobile/ui/widgets/plugin_actions.dart';

class EpisodeContextMenu extends StatefulWidget {
  final PinepodsEpisode episode;
  final VoidCallback? onSave;
  final VoidCallback? onRemoveSaved;
  final VoidCallback? onDownload;
  final VoidCallback? onLocalDownload;
  final VoidCallback? onDeleteLocalDownload;
  final VoidCallback? onQueue;
  /// Add to the 'top' or 'bottom' of the queue instead of the user's default.
  final void Function(String position)? onQueueAt;
  final VoidCallback? onMarkComplete;
  final VoidCallback? onDismiss;
  final VoidCallback? onPodcastTap;
  /// Shown on a collection's page: removes the episode from that collection.
  final VoidCallback? onRemoveFromCollection;
  /// Shown on the inbox: takes the episode out of it.
  final VoidCallback? onRemoveFromInbox;
  /// After it was put in the inbox: a finished episode no longer is.
  final VoidCallback? onAddedToInbox;
  final bool isDownloadedLocally;

  const EpisodeContextMenu({
    Key? key,
    required this.episode,
    this.onSave,
    this.onRemoveSaved,
    this.onDownload,
    this.onLocalDownload,
    this.onDeleteLocalDownload,
    this.onQueue,
    this.onQueueAt,
    this.onMarkComplete,
    this.onDismiss,
    this.onPodcastTap,
    this.onRemoveFromCollection,
    this.onRemoveFromInbox,
    this.onAddedToInbox,
    this.isDownloadedLocally = false,
  }) : super(key: key);

  @override
  State<EpisodeContextMenu> createState() => _EpisodeContextMenuState();
}

class _EpisodeContextMenuState extends State<EpisodeContextMenu> {
  bool _queueChoicesOpen = false;

  PinepodsEpisode get episode => widget.episode;
  VoidCallback? get onSave => widget.onSave;
  VoidCallback? get onRemoveSaved => widget.onRemoveSaved;
  VoidCallback? get onDownload => widget.onDownload;
  VoidCallback? get onLocalDownload => widget.onLocalDownload;
  VoidCallback? get onDeleteLocalDownload => widget.onDeleteLocalDownload;
  VoidCallback? get onQueue => widget.onQueue;
  void Function(String position)? get onQueueAt => widget.onQueueAt;
  VoidCallback? get onMarkComplete => widget.onMarkComplete;
  VoidCallback? get onDismiss => widget.onDismiss;
  VoidCallback? get onPodcastTap => widget.onPodcastTap;
  bool get isDownloadedLocally => widget.isDownloadedLocally;

  @override
  Widget build(BuildContext context) {
    return GestureDetector(
      onTap: onDismiss, // Dismiss when tapping outside
      child: Container(
        color: Colors.black.withOpacity(0.3), // Semi-transparent overlay
        child: Center(
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 20),
            child: GestureDetector(
              onTap: () {}, // Prevent dismissal when tapping the menu itself
              child: Material(
                color: Theme.of(context).cardColor,
                borderRadius: BorderRadius.circular(12),
                elevation: 10,
                child: Container(
                  padding: const EdgeInsets.all(16),
                  constraints: const BoxConstraints(
                    maxWidth: 300,
                    maxHeight: 400,
                  ),
                  child: SingleChildScrollView(
                  child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    // Episode title
                    Text(
                      episode.episodeTitle,
                      style: const TextStyle(
                        fontSize: 16,
                        fontWeight: FontWeight.w600,
                      ),
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                    ),
                    const SizedBox(height: 8),
                    InkWell(
                      onTap: onPodcastTap,
                      borderRadius: BorderRadius.circular(4),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Flexible(
                            child: Text(
                              episode.podcastName,
                              style: TextStyle(
                                fontSize: 14,
                                color: Theme.of(context).primaryColor,
                                decoration: onPodcastTap != null
                                    ? TextDecoration.underline
                                    : null,
                                decorationColor: Theme.of(context).primaryColor,
                              ),
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                            ),
                          ),
                          if (onPodcastTap != null) ...[
                            const SizedBox(width: 4),
                            Icon(
                              PhosphorIconsRegular.caretRight,
                              size: 16,
                              color: Theme.of(context).primaryColor,
                            ),
                          ],
                        ],
                      ),
                    ),
                    const SizedBox(height: 16),
                    const Divider(height: 1),
                    const SizedBox(height: 8),
                    
                    // Menu options
                    if (widget.onRemoveFromInbox != null)
                      _buildMenuOption(
                        context,
                        icon: PhosphorIconsRegular.x,
                        text: L.of(context)!.inbox_remove,
                        onTap: widget.onRemoveFromInbox,
                      ),

                    _buildMenuOption(
                      context,
                      icon: episode.saved ? PhosphorIconsFill.bookmarkSimple : PhosphorIconsRegular.bookmarkSimple,
                      text: episode.saved ? L.of(context)!.remove_from_saved : L.of(context)!.save_episode,
                      onTap: episode.saved ? onRemoveSaved : onSave,
                    ),

                    if (episode.episodeId > 0)
                      _buildMenuOption(
                        context,
                        icon: PhosphorIconsRegular.folderPlus,
                        text: L.of(context)!.add_to_collection_menu,
                        onTap: () {
                          // Dismiss first and open the picker from the root navigator, as
                          // some callers dismiss with Navigator.pop.
                          final rootContext = Navigator.of(context, rootNavigator: true).context;
                          widget.onDismiss?.call();
                          showAddToCollectionSheet(rootContext,
                              episodes: [(episode.episodeId, episode.isYoutube)]);
                        },
                      ),

                    if (episode.episodeId > 0)
                      _buildMenuOption(
                        context,
                        icon: PhosphorIconsRegular.tag,
                        text: L.of(context)!.labels_menu,
                        onTap: () {
                          final rootContext = Navigator.of(context, rootNavigator: true).context;
                          widget.onDismiss?.call();
                          showLabelsSheet(rootContext, episodes: [(episode.episodeId, episode.isYoutube)]);
                        },
                      ),

                    if (widget.onRemoveFromCollection != null)
                      _buildMenuOption(
                        context,
                        icon: PhosphorIconsRegular.folderMinus,
                        text: L.of(context)!.remove_from_collection,
                        onTap: widget.onRemoveFromCollection,
                      ),
                    
                    _buildMenuOption(
                      context,
                      icon: isDownloadedLocally ? PhosphorIconsRegular.trashSimple : PhosphorIconsRegular.downloadSimple,
                      text: isDownloadedLocally ? L.of(context)!.delete_local_download : L.of(context)!.download_to_phone,
                      onTap: isDownloadedLocally ? onDeleteLocalDownload : onLocalDownload,
                    ),

                    if (episode.downloaded || ServerFeatures.current.value.serverDownloads)
                      _buildMenuOption(
                        context,
                        icon: episode.downloaded ? PhosphorIconsRegular.cloudSlash : PhosphorIconsRegular.cloudArrowDown,
                        text: episode.downloaded ? L.of(context)!.delete_from_server : L.of(context)!.download_to_server,
                        onTap: onDownload,
                      ),
                    
                    _buildMenuOption(
                      context,
                      icon: PhosphorIconsRegular.queue,
                      text: episode.queued ? L.of(context)!.remove_from_queue : L.of(context)!.add_to_queue,
                      onTap: onQueue,
                      trailing: !episode.queued && onQueueAt != null
                          ? IconButton(
                              tooltip: L.of(context)!.choose_top_or_bottom,
                              visualDensity: VisualDensity.compact,
                              icon: Icon(
                                _queueChoicesOpen
                                    ? PhosphorIconsRegular.caretUp
                                    : PhosphorIconsRegular.caretDown,
                                size: 18,
                              ),
                              onPressed: () => setState(() => _queueChoicesOpen = !_queueChoicesOpen),
                            )
                          : null,
                    ),
                    if (_queueChoicesOpen && !episode.queued && onQueueAt != null) ...[
                      _buildMenuOption(
                        context,
                        icon: PhosphorIconsRegular.arrowLineUp,
                        text: L.of(context)!.add_to_top_of_queue,
                        onTap: () => onQueueAt!('top'),
                        indent: 32,
                      ),
                      _buildMenuOption(
                        context,
                        icon: PhosphorIconsRegular.arrowLineDown,
                        text: L.of(context)!.add_to_bottom_of_queue,
                        onTap: () => onQueueAt!('bottom'),
                        indent: 32,
                      ),
                    ],
                    
                    if (widget.onRemoveFromInbox == null && episode.episodeId > 0) _buildInboxOption(),

                    _buildMenuOption(
                      context,
                      icon: episode.completed ? PhosphorIconsFill.checkCircle : PhosphorIconsRegular.checkCircle,
                      text: episode.completed ? L.of(context)!.mark_as_incomplete : L.of(context)!.mark_as_complete,
                      onTap: onMarkComplete,
                    ),

                    if (episode.episodeId > 0) _buildHideOption(context),

                    _buildPlayOnOption(context),

                    if (episode.episodeId > 0)
                      PluginMenuSection(
                        target: PluginTarget.episode(episode.episodeId, isYoutube: episode.isYoutube),
                        headerPadding: const EdgeInsets.fromLTRB(8, 4, 8, 4),
                        onPicked: onDismiss,
                        row: (icon, text, onTap) => _buildMenuOption(context, icon: icon, text: text, onTap: onTap),
                      ),
                  ],
                  ),
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildInboxOption() {
    final key = (episode.episodeId, episode.isYoutube);
    return InInboxBuilder(
      episodes: [key],
      builder: (context, inInbox) => _buildMenuOption(
        context,
        icon: inInbox ? PhosphorIconsFill.tray : PhosphorIconsRegular.tray,
        text: inInbox ? L.of(context)!.inbox_remove : L.of(context)!.inbox_add,
        onTap: () async {
          final rootContext = Navigator.of(context, rootNavigator: true).context;
          final onAdded = widget.onAddedToInbox;
          widget.onDismiss?.call();
          final done = await setInInbox(rootContext, [key], !inInbox, wereHidden: HiddenEpisodes.instance.isHidden(episode));
          if (done && !inInbox) onAdded?.call();
        },
      ),
    );
  }

  Widget _buildHideOption(BuildContext context) {
    final hidden = HiddenEpisodes.instance.isHidden(episode);
    return _buildMenuOption(
      context,
      icon: hidden ? PhosphorIconsRegular.eye : PhosphorIconsRegular.eyeSlash,
      text: hidden ? L.of(context)!.unhide_episode : L.of(context)!.hide_episode,
      onTap: () {
        final rootContext = Navigator.of(context, rootNavigator: true).context;
        widget.onDismiss?.call();
        setEpisodesHidden(rootContext, [(episode.episodeId, episode.isYoutube)], !hidden);
      },
    );
  }

  /// "Play on device…" — only shown while another device is online.
  Widget _buildPlayOnOption(BuildContext context) {
    final service = GlobalServices.nowPlayingService;
    if (service == null) return const SizedBox.shrink();
    return ValueListenableBuilder<List<NowPlayingDevice>>(
      valueListenable: service.devices,
      builder: (context, deviceList, _) {
        if (!deviceList.any((d) => d.supports('play_episode'))) {
          return const SizedBox.shrink();
        }
        return _buildMenuOption(
          context,
          icon: PhosphorIconsRegular.screencast,
          text: L.of(context)!.play_on_device,
          onTap: () {
            // Some callers dismiss with Navigator.pop, so dismiss first and open
            // the picker from the root navigator's (still-mounted) context.
            final rootContext = Navigator.of(context, rootNavigator: true).context;
            onDismiss?.call();
            showPlayOnDevicePicker(
              rootContext,
              episodeId: episode.episodeId,
              isYoutube: episode.isYoutube,
            );
          },
        );
      },
    );
  }

  Widget _buildMenuOption(
    BuildContext context, {
    required IconData icon,
    required String text,
    VoidCallback? onTap,
    bool enabled = true,
    Widget? trailing,
    double indent = 0,
  }) {
    return InkWell(
      onTap: enabled ? onTap : null,
      borderRadius: BorderRadius.circular(8),
      child: Padding(
        padding: EdgeInsets.fromLTRB(8 + indent, trailing != null ? 4 : 12, 8, trailing != null ? 4 : 12),
        child: Row(
          children: [
            Icon(
              icon,
              size: 20,
              color: enabled 
                ? Theme.of(context).iconTheme.color 
                : Theme.of(context).disabledColor,
            ),
            const SizedBox(width: 12),
            Expanded(
              child: Text(
                text,
                style: TextStyle(
                  fontSize: 14,
                  color: enabled 
                    ? Theme.of(context).textTheme.bodyLarge?.color 
                    : Theme.of(context).disabledColor,
                ),
              ),
            ),
            if (trailing != null) trailing,
          ],
        ),
      ),
    );
  }
}