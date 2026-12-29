import 'package:flutter/material.dart';
import 'package:pinepods_mobile/l10n/L.dart';

/// A podcast's number of new episodes, up to "99+".
class NewEpisodesBadge extends StatelessWidget {
  final int count;

  const NewEpisodesBadge({super.key, required this.count});

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Container(
      constraints: const BoxConstraints(minWidth: 20),
      padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 2),
      decoration: BoxDecoration(
        color: theme.colorScheme.primary,
        borderRadius: BorderRadius.circular(10),
      ),
      child: Text(
        count > 99 ? '99+' : '$count',
        semanticsLabel: L.of(context)!.new_episodes_count(count),
        textAlign: TextAlign.center,
        style: theme.textTheme.labelSmall?.copyWith(
          color: theme.colorScheme.onPrimary,
          fontWeight: FontWeight.bold,
        ),
      ),
    );
  }
}
