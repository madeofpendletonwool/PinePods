import 'package:flutter/material.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';

/// The priorities the server stores, highest first.
const podcastPriorities = [2, 1, 0, -1, -2];

String podcastPriorityLabel(BuildContext context, int priority) {
  final l = L.of(context)!;
  return switch (priority) {
    >= 2 => l.priority_highest,
    1 => l.priority_high,
    0 => l.priority_normal,
    -1 => l.priority_low,
    _ => l.priority_lowest,
  };
}

/// Ask for a podcast's priority. Null when dismissed.
Future<int?> showPodcastPriorityPicker(BuildContext context, int current) {
  return showDialog<int>(
    context: context,
    builder: (context) => SimpleDialog(
      title: Text(L.of(context)!.podcast_priority),
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(24, 0, 24, 8),
          child: Text(L.of(context)!.podcast_priority_description, style: Theme.of(context).textTheme.bodySmall),
        ),
        for (final priority in podcastPriorities)
          ListTile(
            contentPadding: const EdgeInsets.symmetric(horizontal: 24),
            title: Text(podcastPriorityLabel(context, priority)),
            selected: priority == current,
            trailing: priority == current ? const Icon(PhosphorIconsRegular.check) : null,
            onTap: () => Navigator.pop(context, priority),
          ),
      ],
    ),
  );
}
