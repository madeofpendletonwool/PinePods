// What plugins can do with an episode or a podcast, as a part of their menus, and doing it.
// Everything a plugin says is shown under its name, so it can't pass for the app itself.
import 'dart:async';

import 'package:flutter/material.dart';
import 'package:pinepods_mobile/entities/plugin.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/plugins/plugin_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';

/// The icon for a name plugins can use; the plug for any other.
IconData pluginIcon(String name) => switch (name) {
      'speaker' => PhosphorIconsRegular.speakerHifi,
      'tv' => PhosphorIconsRegular.television,
      'play' => PhosphorIconsRegular.play,
      'queue' => PhosphorIconsRegular.queue,
      'send' => PhosphorIconsRegular.paperPlaneTilt,
      'download' => PhosphorIconsRegular.downloadSimple,
      'upload' => PhosphorIconsRegular.uploadSimple,
      'link' => PhosphorIconsRegular.link,
      'refresh' => PhosphorIconsRegular.arrowsClockwise,
      'check' => PhosphorIconsRegular.check,
      'star' => PhosphorIconsRegular.star,
      'heart' => PhosphorIconsRegular.heart,
      'bookmark' => PhosphorIconsRegular.bookmarkSimple,
      'bell' => PhosphorIconsRegular.bell,
      'home' => PhosphorIconsRegular.house,
      'lightbulb' => PhosphorIconsRegular.lightbulb,
      'note' => PhosphorIconsRegular.note,
      'gear' => PhosphorIconsRegular.gear,
      'trash' => PhosphorIconsRegular.trash,
      _ => PhosphorIconsRegular.plug,
    };

/// What to tell the user about how an action went.
String pluginOutcomeText(String plugin, PluginOutcome outcome) {
  final l = L.current;
  if (outcome.message != null) return '$plugin: ${outcome.message}';
  if (outcome.ok) return '$plugin: ${l.done}';
  return switch (outcome.reason) {
    'offline' => l.plugin_error_offline(plugin),
    'timeout' => l.plugin_error_timeout(plugin),
    'not_found' => l.plugin_error_not_found(plugin),
    'too_many' => l.plugin_error_too_many,
    'no_connection' => l.plugin_error_no_connection,
    _ => l.plugin_error_refused(plugin),
  };
}

/// Ask first if the plugin wants that, do it, and say how it went. [context] has to outlive the
/// menu the action was picked from.
Future<void> runPluginAction(
  BuildContext context,
  PluginInterface plugin,
  PluginAction action,
  PluginTarget target,
) async {
  final messenger = ScaffoldMessenger.maybeOf(context);
  final question = action.confirm;
  if (question != null) {
    final l = L.of(context)!;
    final sure = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(plugin.name),
        content: Text(question),
        actions: [
          TextButton(style: accentTextButton(context), onPressed: () => Navigator.pop(context, false), child: Text(l.cancel_button_label)),
          TextButton(style: accentTextButton(context), onPressed: () => Navigator.pop(context, true), child: Text(action.label)),
        ],
      ),
    );
    if (sure != true) return;
  }
  // The plugin can take a while. Shown at once instead of after what's said already.
  messenger
    ?..clearSnackBars()
    ..removeCurrentSnackBar();
  final waiting = messenger?.showSnackBar(
      SnackBar(content: Text('${plugin.name}: ${action.label}…'), duration: const Duration(seconds: 40)));
  var closed = false;
  unawaited(waiting?.closed.then((_) => closed = true));
  final outcome = await PluginService.instance.run(plugin.id, action, target);
  if (!closed) waiting?.close();
  messenger?.showSnackBar(SnackBar(content: Text(pluginOutcomeText(plugin.name, outcome))));
}

/// The part of a menu with what plugins offer for [target], grouped by plugin. Nothing while
/// there is nothing; what the server answers later is added while the menu is open.
class PluginMenuSection extends StatefulWidget {
  final PluginTarget target;

  /// Close the menu.
  final VoidCallback? onPicked;

  /// A row in the menu's own style.
  final Widget Function(IconData icon, String text, VoidCallback onTap) row;
  final EdgeInsetsGeometry headerPadding;

  const PluginMenuSection({
    super.key,
    required this.target,
    required this.row,
    required this.headerPadding,
    this.onPicked,
  });

  @override
  State<PluginMenuSection> createState() => _PluginMenuSectionState();
}

class _PluginMenuSectionState extends State<PluginMenuSection> {
  @override
  void initState() {
    super.initState();
    PluginService.instance.ensureFresh();
  }

  void _pick(PluginInterface plugin, PluginAction action) {
    // The menu goes away; some are closed with Navigator.pop.
    final rootContext = Navigator.of(context, rootNavigator: true).context;
    widget.onPicked?.call();
    unawaited(runPluginAction(rootContext, plugin, action, widget.target));
  }

  @override
  Widget build(BuildContext context) {
    final muted = softNeutral(Theme.of(context)).withValues(alpha: 0.7);
    return ValueListenableBuilder<List<PluginInterface>>(
      valueListenable: PluginService.instance.interfaces,
      builder: (context, plugins, _) => Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (PluginService.instance.enabled)
            for (final plugin in plugins)
              if (plugin.actionsAt(widget.target.place) case final actions when actions.isNotEmpty) ...[
                const Divider(height: 17),
                Padding(
                  padding: widget.headerPadding,
                  child: Semantics(
                    header: true,
                    child: Row(
                      children: [
                        Icon(PhosphorIconsRegular.plug, size: 14, color: muted),
                        const SizedBox(width: 6),
                        Flexible(
                          child: Text(
                            plugin.name,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(fontSize: 12, fontWeight: FontWeight.w600, color: muted),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
                for (final action in actions)
                  widget.row(pluginIcon(action.icon), action.label, () => _pick(plugin, action)),
              ],
        ],
      ),
    );
  }
}

/// [PluginMenuSection] as the last entry of a popup menu.
class PluginPopupMenuEntry extends PopupMenuEntry<String> {
  final PluginTarget target;

  const PluginPopupMenuEntry({super.key, required this.target});

  /// Only says where the menu opens when another entry is the initial one.
  @override
  double get height => 0;

  @override
  bool represents(String? value) => false;

  @override
  State<PluginPopupMenuEntry> createState() => _PluginPopupMenuEntryState();
}

class _PluginPopupMenuEntryState extends State<PluginPopupMenuEntry> {
  @override
  Widget build(BuildContext context) => PluginMenuSection(
        target: widget.target,
        headerPadding: const EdgeInsets.fromLTRB(16, 4, 16, 0),
        onPicked: () => Navigator.pop(context),
        row: (icon, text, onTap) => ListTile(
          contentPadding: const EdgeInsets.symmetric(horizontal: 16),
          leading: Icon(icon),
          title: Text(text),
          onTap: onTap,
        ),
      );
}
