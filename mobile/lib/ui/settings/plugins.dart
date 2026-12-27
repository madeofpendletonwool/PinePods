// The user's plugins: what they say about themselves, their settings and actions, and taking
// their access away. They're created on the web, where their token can be copied.
import 'dart:async';

import 'package:flutter/material.dart';
import 'package:intl/intl.dart';
import 'package:pinepods_mobile/entities/plugin.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/services/pinepods/server_features.dart';
import 'package:pinepods_mobile/services/plugins/plugin_service.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/settings/plugin_settings_form.dart';
import 'package:pinepods_mobile/ui/settings/settings_section_label.dart';
import 'package:pinepods_mobile/ui/themes.dart';
import 'package:pinepods_mobile/ui/widgets/plugin_actions.dart';
import 'package:pinepods_mobile/ui/widgets/soft_ui.dart';
import 'package:url_launcher/url_launcher.dart';

/// Where people find plugins. Only ever opened in the browser: the app doesn't contact it.
final _directory = Uri.parse('https://www.pinepods.online/plugins');

/// The way to [PluginsPage] in the settings; nothing while plugins are off.
class PluginsSettingsEntry extends StatelessWidget {
  const PluginsSettingsEntry({super.key});

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    return ValueListenableBuilder<ServerFeatures>(
      valueListenable: ServerFeatures.current,
      builder: (context, features, _) => !features.plugins
          ? const SizedBox.shrink()
          : ListTile(
              leading: const Icon(PhosphorIconsRegular.plugs),
              title: Text(l.plugins_title),
              subtitle: Text(l.plugins_description),
              trailing: const Icon(PhosphorIconsRegular.caretRight, size: 16),
              onTap: () => Navigator.push(
                context,
                MaterialPageRoute<void>(builder: (context) => const PluginsPage()),
              ),
            ),
    );
  }
}

class PluginsPage extends StatefulWidget {
  const PluginsPage({super.key});

  @override
  State<PluginsPage> createState() => _PluginsPageState();
}

class _PluginsPageState extends State<PluginsPage> {
  final _service = PluginService.instance;
  List<PluginEntry>? _plugins;
  bool _failed = false;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    try {
      await _service.checkEnabled();
      if (!_service.enabled) return;
      final (plugins, _) = await (_service.plugins(), _service.refresh()).wait;
      if (mounted) {
        setState(() {
          _plugins = plugins;
          _failed = false;
        });
      }
    } catch (_) {
      if (mounted) setState(() => _failed = true);
    }
  }

  void _retry() {
    setState(() => _failed = false);
    unawaited(_load());
  }

  Future<void> _browse() async {
    final messenger = ScaffoldMessenger.of(context);
    final failed = L.of(context)!.plugins_browse_failed('$_directory');
    var opened = false;
    try {
      opened = await launchUrl(_directory, mode: LaunchMode.externalApplication);
    } catch (_) {
      // No browser.
    }
    if (!opened) messenger.showSnackBar(SnackBar(content: Text(failed)));
  }

  Future<void> _open(PluginEntry plugin) async {
    final revoked = await Navigator.push<bool>(
      context,
      MaterialPageRoute(builder: (context) => PluginPage(plugin: plugin)),
    );
    if (revoked != true || !mounted) return;
    setState(() => _plugins = [...?_plugins?.where((p) => p.id != plugin.id)]);
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    return Scaffold(
      appBar: AppBar(title: Text(l.plugins_title)),
      body: RefreshIndicator(
        onRefresh: _load,
        child: ValueListenableBuilder<ServerFeatures>(
          valueListenable: ServerFeatures.current,
          builder: (context, features, _) => ValueListenableBuilder<List<PluginInterface>>(
            valueListenable: _service.interfaces,
            builder: (context, interfaces, _) => ListView(
              physics: const AlwaysScrollableScrollPhysics(),
              children: features.plugins
                  ? _content(context, interfaces)
                  : [SoftEmptyState(icon: PhosphorIconsRegular.plugs, title: l.plugins_off)],
            ),
          ),
        ),
      ),
    );
  }

  List<Widget> _content(BuildContext context, List<PluginInterface> interfaces) {
    final l = L.of(context)!;
    final plugins = _plugins;
    if (plugins == null) {
      return [
        _failed
            ? SoftEmptyState(
                icon: PhosphorIconsRegular.warningCircle,
                title: l.plugins_load_failed,
                body: l.check_connection_try_again,
                action: FilledButton.tonal(onPressed: _retry, child: Text(l.retry)),
              )
            : const Padding(
                padding: EdgeInsets.all(48),
                child: Center(child: CircularProgressIndicator()),
              ),
      ];
    }
    if (plugins.isEmpty) {
      return [
        SoftEmptyState(
          icon: PhosphorIconsRegular.plugs,
          title: l.plugins_none,
          body: l.plugins_none_description,
          action: ElevatedButton.icon(
            icon: const Icon(PhosphorIconsRegular.arrowSquareOut, size: 18),
            label: Text(l.plugins_browse),
            onPressed: _browse,
          ),
        ),
      ];
    }
    final small = Theme.of(context).textTheme.bodySmall;
    return [
      Padding(padding: const EdgeInsets.all(16), child: Text(l.plugins_intro, style: small)),
      for (final plugin in plugins)
        Card(
          margin: const EdgeInsets.fromLTRB(16, 0, 16, 12),
          child: InkWell(
            onTap: () => _open(plugin),
            child: Padding(
              padding: const EdgeInsets.fromLTRB(16, 14, 12, 14),
              child: Row(
                children: [
                  Expanded(
                    child: _PluginSummary(
                      plugin: plugin,
                      described: interfaces.where((i) => i.id == plugin.id).firstOrNull,
                      withName: true,
                    ),
                  ),
                  const SizedBox(width: 8),
                  Icon(PhosphorIconsRegular.caretRight, size: 16, color: softNeutral(Theme.of(context))),
                ],
              ),
            ),
          ),
        ),
      Padding(padding: const EdgeInsets.fromLTRB(16, 4, 16, 4), child: Text(l.plugins_create_on_web, style: small)),
      Align(
        alignment: AlignmentDirectional.centerStart,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(8, 0, 8, 24),
          child: TextButton.icon(
            style: accentTextButton(context),
            icon: const Icon(PhosphorIconsRegular.arrowSquareOut, size: 18),
            label: Text(l.plugins_browse),
            onPressed: _browse,
          ),
        ),
      ),
    ];
  }
}

/// Description, connection and status.
class _PluginSummary extends StatelessWidget {
  final PluginEntry plugin;
  final PluginInterface? described;
  final bool withName;

  const _PluginSummary({required this.plugin, required this.described, this.withName = false});

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final theme = Theme.of(context);
    final described = this.described, seen = plugin.lastSeen;
    final muted = theme.textTheme.bodySmall!;
    final background = withName ? theme.cardTheme.color ?? theme.cardColor : theme.scaffoldBackgroundColor;
    final dark = isDarkColor(background);
    // Some themes have cards in a colour of their own.
    Color? legible(Color color) {
      final a = color.computeLuminance() + 0.05, b = background.computeLuminance() + 0.05;
      return (a > b ? a / b : b / a) >= 3 ? color : null;
    }

    Widget line(IconData icon, Color? color, String text, {String? means}) => Padding(
          padding: const EdgeInsets.only(top: 6),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Padding(
                padding: const EdgeInsets.only(top: 1),
                child: Icon(icon, size: 15, color: color ?? muted.color, semanticLabel: means),
              ),
              const SizedBox(width: 6),
              Expanded(child: Text(text, style: muted)),
            ],
          ),
        );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (withName) Text(plugin.name, style: theme.textTheme.titleMedium),
        if (described?.description case final text?)
          Padding(padding: EdgeInsets.only(top: withName ? 2 : 0), child: Text(text, style: theme.textTheme.bodyMedium)),
        if (described != null)
          described.connected
              ? line(PhosphorIconsRegular.plugsConnected, legible((dark ? Colors.green[400] : Colors.green[900])!), l.plugin_connected)
              : line(PhosphorIconsRegular.plugs, null, l.plugin_not_connected)
        else
          line(
            PhosphorIconsRegular.clock,
            null,
            seen == null
                ? l.plugin_never_used
                : l.plugin_last_used(DateFormat.yMMMd(Localizations.localeOf(context).toString()).format(seen)),
          ),
        if (described?.statusText case final text?)
          switch (described!.state) {
            PluginState.warning =>
              line(PhosphorIconsRegular.warning, legible(dark ? Colors.amber : Colors.orange[900]!), text, means: l.plugin_state_warning),
            PluginState.error => line(PhosphorIconsRegular.warningCircle, legible(theme.colorScheme.error), text, means: l.plugin_state_error),
            _ => line(PhosphorIconsRegular.info, null, text),
          },
      ],
    );
  }
}

/// One plugin. Pops with true once it's revoked.
class PluginPage extends StatefulWidget {
  final PluginEntry plugin;

  const PluginPage({super.key, required this.plugin});

  @override
  State<PluginPage> createState() => _PluginPageState();
}

class _PluginPageState extends State<PluginPage> {
  final _service = PluginService.instance;
  final _form = GlobalKey<PluginSettingsFormState>();

  /// The action under way.
  String? _running;
  bool _revoking = false;

  PluginEntry get _plugin => widget.plugin;

  void _say(String text) => ScaffoldMessenger.of(context)
    ..clearSnackBars()
    ..showSnackBar(SnackBar(content: Text(text)));

  Future<void> _run(PluginInterface plugin, PluginAction action) async {
    if (_form.currentState?.changed ?? false) return _say(L.of(context)!.plugin_save_first);
    setState(() => _running = action.id);
    await runPluginAction(context, plugin, action, const PluginTarget.settings());
    if (!mounted) return;
    setState(() => _running = null);
    // Its status may have changed with that.
    unawaited(_service.refresh().catchError((_) {}));
  }

  Future<void> _revoke() async {
    final l = L.of(context)!;
    final sure = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text(l.plugin_revoke_title(_plugin.name)),
        content: Text(l.plugin_revoke_confirm),
        actions: [
          TextButton(style: accentTextButton(context), onPressed: () => Navigator.pop(context, false), child: Text(l.cancel_button_label)),
          TextButton(
            onPressed: () => Navigator.pop(context, true),
            style: TextButton.styleFrom(foregroundColor: Theme.of(context).colorScheme.error),
            child: Text(l.plugin_revoke),
          ),
        ],
      ),
    );
    if (sure != true || !mounted) return;
    setState(() => _revoking = true);
    try {
      await _service.revoke(_plugin.id);
      if (!mounted) return;
      _say(l.plugin_revoked(_plugin.name));
      Navigator.pop(context, true);
    } catch (_) {
      if (!mounted) return;
      setState(() => _revoking = false);
      _say(l.plugin_revoke_failed(_plugin.name));
    }
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final error = Theme.of(context).colorScheme.error;
    return Scaffold(
      appBar: AppBar(title: Text(_plugin.name)),
      body: ValueListenableBuilder<List<PluginInterface>>(
        valueListenable: _service.interfaces,
        builder: (context, interfaces, _) {
          final described = interfaces.where((i) => i.id == _plugin.id).firstOrNull;
          final actions = described?.actionsAt(PluginPlace.settings) ?? const [];
          return SingleChildScrollView(
            padding: const EdgeInsets.only(bottom: 32),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 16, 16, 0),
                  child: _PluginSummary(plugin: _plugin, described: described),
                ),
                if (described?.hasSettings ?? false) ...[
                  SettingsDividerLabel(label: l.settings_label),
                  const Divider(),
                  PluginSettingsForm(key: _form, pluginId: _plugin.id, pluginName: _plugin.name),
                ],
                if (described != null && actions.isNotEmpty) ...[
                  SettingsDividerLabel(label: l.plugin_actions),
                  const Divider(),
                  Padding(
                    padding: const EdgeInsets.fromLTRB(16, 8, 16, 0),
                    child: Wrap(
                      spacing: 8,
                      runSpacing: 4,
                      children: [
                        for (final action in actions)
                          OutlinedButton.icon(
                            icon: _running == action.id
                                ? const SizedBox.square(dimension: 18, child: CircularProgressIndicator(strokeWidth: 2))
                                : Icon(pluginIcon(action.icon), size: 18),
                            label: Text(action.label),
                            onPressed: _running != null ? null : () => _run(described, action),
                          ),
                      ],
                    ),
                  ),
                ],
                if (!(described?.hasSettings ?? false) && actions.isEmpty)
                  Padding(padding: const EdgeInsets.all(16), child: Text(l.plugin_no_settings)),
                const Divider(height: 48),
                Align(
                  alignment: AlignmentDirectional.centerStart,
                  child: Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 8),
                    child: TextButton.icon(
                      style: TextButton.styleFrom(foregroundColor: error),
                      icon: const Icon(PhosphorIconsRegular.trash, size: 18),
                      label: Text(l.plugin_revoke),
                      onPressed: _revoking ? null : _revoke,
                    ),
                  ),
                ),
              ],
            ),
          );
        },
      ),
    );
  }
}
