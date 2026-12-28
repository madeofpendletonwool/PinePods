import 'package:flutter/material.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/download/phone_downloads.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/download_centre.dart';
import 'package:pinepods_mobile/ui/tab_navigator.dart';
import 'package:pinepods_mobile/ui/utils/download_text.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';

/// A slim bar above the mini player while several episodes are on their way to the phone.
/// Opens the download centre.
class DownloadStatusBar extends StatelessWidget {
  const DownloadStatusBar({super.key, this.queue});

  final PhoneDownloads? queue;

  @override
  Widget build(BuildContext context) {
    final queue = this.queue ?? PhoneDownloads.instance;
    if (queue == null) return const SizedBox.shrink();
    return ListenableBuilder(
      listenable: Listenable.merge([queue, DownloadCentre.isOpen]),
      builder: (context, _) {
        final visible = queue.isBusy && queue.totalCount > 1 && !DownloadCentre.isOpen.value;
        return AnimatedSize(
          duration: const Duration(milliseconds: 250),
          curve: Curves.easeOut,
          alignment: Alignment.topCenter,
          child: visible ? _bar(context, queue) : const SizedBox(width: double.infinity),
        );
      },
    );
  }

  Widget _bar(BuildContext context, PhoneDownloads queue) {
    final theme = Theme.of(context);
    final l = L.of(context)!;
    final hold = queue.hold;
    final accent = readableAccent(theme, theme.colorScheme.surface);
    return Material(
      color: theme.colorScheme.surface,
      shape: Border(top: Divider.createBorderSide(context, color: theme.dividerColor)),
      child: InkWell(
        key: const Key('downloadstatusbar'),
        onTap: () => openDownloadCentre(tabNavigatorKey.currentContext ?? context),
        child: Tooltip(
          message: l.open_downloads,
          excludeFromSemantics: true,
          child: Padding(
            padding: const EdgeInsets.fromLTRB(16, 9, 12, 9),
            // The figures tick; the bar around them doesn't have to.
            child: ValueListenableBuilder<int>(
              valueListenable: queue.progress,
              builder: (context, _, __) {
                final left = queue.timeLeft;
                return Row(
                  children: [
                    SizedBox.square(
                      dimension: 22,
                      child: Stack(
                        fit: StackFit.expand,
                        children: [
                          CircularProgressIndicator(
                            value: queue.overallProgress,
                            strokeWidth: 2.5,
                            color: hold == null ? accent : theme.hintColor,
                            backgroundColor: softFill(theme),
                          ),
                          Icon(
                            hold == null ? PhosphorIconsRegular.downloadSimple : waitIcon(hold),
                            size: 12,
                            color: softNeutral(theme).withValues(alpha: 0.8),
                          ),
                        ],
                      ),
                    ),
                    const SizedBox(width: 12),
                    Expanded(
                      child: Text(
                        downloadsHeadline(l, queue),
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: theme.textTheme.bodySmall!.copyWith(
                          fontWeight: FontWeight.w600,
                          color: softNeutral(theme),
                        ),
                      ),
                    ),
                    if (hold != null || left != null)
                      Flexible(
                        child: Padding(
                          padding: const EdgeInsets.only(left: 8),
                          child: Text(
                            hold == null ? timeLeftText(l, left!) : l.downloads_of(queue.doneCount, queue.totalCount),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor),
                          ),
                        ),
                      ),
                    const SizedBox(width: 4),
                    Icon(PhosphorIconsRegular.caretRight, size: 14, color: theme.hintColor),
                  ],
                );
              },
            ),
          ),
        ),
      ),
    );
  }
}
