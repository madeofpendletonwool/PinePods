import 'package:flutter/material.dart';
import 'package:pinepods_mobile/core/download_plan.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/download/phone_downloads.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/download_centre.dart';
import 'package:pinepods_mobile/ui/utils/download_text.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';

/// On the Downloads page: what's still on its way to the phone, or didn't make it.
class PhoneDownloadsCard extends StatelessWidget {
  const PhoneDownloadsCard({super.key, this.queue});

  final PhoneDownloads? queue;

  @override
  Widget build(BuildContext context) {
    final queue = this.queue ?? PhoneDownloads.instance;
    if (queue == null) return const SizedBox.shrink();
    return ListenableBuilder(
      listenable: queue,
      builder: (context, _) {
        if (queue.items.isEmpty) return const SizedBox.shrink();
        final theme = Theme.of(context);
        final l = L.of(context)!;
        final failed = queue.failed.length;
        final hold = queue.hold;
        final pending = queue.pendingCount > 0;
        return Padding(
          padding: const EdgeInsets.fromLTRB(16, 8, 16, 0),
          child: Material(
            color: softFill(theme),
            borderRadius: BorderRadius.circular(18),
            clipBehavior: Clip.antiAlias,
            child: InkWell(
              key: const Key('phonedownloadscard'),
              onTap: () => openDownloadCentre(context),
              child: Padding(
                padding: const EdgeInsets.fromLTRB(16, 12, 12, 12),
                child: Row(
                  children: [
                    Icon(
                      !pending
                          ? PhosphorIconsRegular.warningCircle
                          : hold == null
                          ? PhosphorIconsRegular.downloadSimple
                          : waitIcon(hold),
                      size: 22,
                      color: readableAccent(theme, theme.scaffoldBackgroundColor),
                    ),
                    const SizedBox(width: 14),
                    Expanded(
                      child: ValueListenableBuilder<int>(
                        valueListenable: queue.progress,
                        builder: (context, _, __) => Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              pending ? downloadsHeadline(l, queue) : l.downloads_some_failed(failed),
                              style: theme.textTheme.bodyLarge!.copyWith(fontWeight: FontWeight.w600),
                            ),
                            if (pending) ...[
                              const SizedBox(height: 8),
                              LinearProgressIndicator(
                                value: queue.overallProgress,
                                minHeight: 5,
                                borderRadius: BorderRadius.circular(3),
                                color: hold == null
                                    ? readableAccent(theme, theme.scaffoldBackgroundColor)
                                    : theme.hintColor,
                                backgroundColor: softFill(theme),
                              ),
                              const SizedBox(height: 5),
                              Text(
                                [
                                  l.bytes_of(formatBytes(queue.receivedBytes), formatBytes(queue.totalBytes)),
                                  if (failed > 0) l.downloads_some_failed(failed),
                                ].join(' · '),
                                style: theme.textTheme.bodySmall!.copyWith(color: theme.hintColor),
                              ),
                            ],
                          ],
                        ),
                      ),
                    ),
                    const SizedBox(width: 8),
                    Icon(PhosphorIconsRegular.caretRight, size: 16, color: theme.hintColor),
                  ],
                ),
              ),
            ),
          ),
        );
      },
    );
  }
}
