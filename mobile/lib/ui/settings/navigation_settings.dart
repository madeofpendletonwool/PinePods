// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'package:flutter/material.dart';
import 'package:provider/provider.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/bloc/ui/pager_bloc.dart';
import 'package:pinepods_mobile/core/tab_return.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';
import 'package:pinepods_mobile/ui/pinepods/app_pages.dart';
import 'package:pinepods_mobile/ui/widgets/pinepods_bottom_nav.dart';

/// Which pages are in the bottom bar and in what order, the page the top bar's button opens,
/// and when the app goes back to its first tab.
class NavigationSettings extends StatefulWidget {
  const NavigationSettings({super.key});

  @override
  State<NavigationSettings> createState() => _NavigationSettingsState();
}

class _NavigationSettingsState extends State<NavigationSettings> {
  late List<String> _order;
  late Set<String> _hidden;
  late String _shortcut;
  late int _returnMinutes;

  @override
  void initState() {
    super.initState();
    final settings = Provider.of<SettingsBloc>(context, listen: false).currentSettings;
    _order = List.of(settings.bottomBarOrder);
    _hidden = settings.bottomBarHidden.toSet();
    _shortcut = settings.topBarShortcut;
    _returnMinutes = settings.returnToFirstTabMinutes;
  }

  void _save() {
    final settings = Provider.of<SettingsBloc>(context, listen: false);
    final pager = Provider.of<PagerBloc>(context, listen: false);
    final before = settings.currentSettings.bottomBarPages;
    final open = pager.page.value < before.length ? before[pager.page.value] : null;

    settings.setBottomBar(_order, _order.where(_hidden.contains).toList());
    settings.setTopBarShortcut(_shortcut);
    settings.setReturnToFirstTabMinutes(_returnMinutes);

    // Tabs are found by position, so stay on the open one wherever it went.
    final after = _order.where((p) => !_hidden.contains(p)).toList();
    final index = open == null ? 0 : after.indexOf(open);
    pager.changePage(index < 0 ? 0 : index);

    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(content: Text(L.of(context)!.navigation_saved), duration: const Duration(seconds: 1)),
    );
    Navigator.pop(context);
  }

  Future<void> _chooseShortcut() async {
    final chosen = await showModalBottomSheet<String>(
      context: context,
      showDragHandle: true,
      isScrollControlled: true,
      builder: (context) => SafeArea(
        child: ConstrainedBox(
          constraints: BoxConstraints(maxHeight: MediaQuery.sizeOf(context).height * 0.7),
          child: ListView(
            shrinkWrap: true,
            children: [
              for (final page in topBarShortcutPages.where(appPageAvailable))
                ListTile(
                  leading: Icon(bottomNavIcon(page, selected: page == _shortcut)),
                  title: Text(bottomNavLabel(context, page)),
                  trailing: page == _shortcut ? const Icon(PhosphorIconsRegular.check) : null,
                  selected: page == _shortcut,
                  onTap: () => Navigator.pop(context, page),
                ),
            ],
          ),
        ),
      ),
    );
    if (chosen != null && mounted) setState(() => _shortcut = chosen);
  }

  String _returnLabel(int minutes) {
    final l = L.of(context)!;
    if (minutes <= 0) return l.return_to_first_tab_never;
    return minutes % 60 == 0 ? l.hours_count(minutes ~/ 60) : l.minutes_count(minutes);
  }

  Future<void> _chooseReturnTime() async {
    final chosen = await showModalBottomSheet<int>(
      context: context,
      showDragHandle: true,
      isScrollControlled: true,
      builder: (context) => SafeArea(
        child: ListView(
          shrinkWrap: true,
          children: [
            for (final minutes in returnToFirstTabChoices)
              ListTile(
                title: Text(_returnLabel(minutes)),
                trailing: minutes == _returnMinutes ? const Icon(PhosphorIconsRegular.check) : null,
                selected: minutes == _returnMinutes,
                onTap: () => Navigator.pop(context, minutes),
              ),
          ],
        ),
      ),
    );
    if (chosen != null && mounted) setState(() => _returnMinutes = chosen);
  }

  Widget _pageTile(int index) {
    final l = L.of(context)!;
    final page = _order[index];
    final shown = !_hidden.contains(page);
    final place = _order.take(index).where((p) => !_hidden.contains(p)).length;
    final onlyOne = shown && _order.where((p) => !_hidden.contains(p)).length == 1;
    final name = bottomNavLabel(context, page);
    return ListTile(
      key: Key(page),
      leading: Icon(bottomNavIcon(page), color: shown ? null : Theme.of(context).disabledColor),
      title: Text(name),
      subtitle: Text(!shown
          ? l.nav_hidden
          : place < bottomBarPinnedCount
              ? l.in_bottom_bar
              : l.under_more),
      trailing: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          Semantics(
            label: l.nav_show_page(name),
            child: Switch.adaptive(
              value: shown,
              // The bar needs at least one page.
              onChanged: onlyOne ? null : (on) => setState(() => on ? _hidden.remove(page) : _hidden.add(page)),
            ),
          ),
          ReorderableDragStartListener(
            index: index,
            child: const Padding(padding: EdgeInsets.all(8), child: Icon(PhosphorIconsRegular.dotsSix)),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final l = L.of(context)!;
    final muted = Theme.of(context).textTheme.bodyMedium?.copyWith(
          color: Theme.of(context).textTheme.bodySmall?.color,
        );
    final shortcut = appPageAvailable(_shortcut) ? _shortcut : defaultTopBarShortcut;
    return Scaffold(
      appBar: AppBar(
        title: Text(l.customize_navigation),
        actions: [
          TextButton(
            onPressed: _save,
            child: Text(l.save, style: TextStyle(color: Theme.of(context).colorScheme.primary)),
          ),
        ],
      ),
      body: ReorderableListView.builder(
        buildDefaultDragHandles: false,
        header: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            ListTile(
              leading: Icon(bottomNavIcon(shortcut)),
              title: Text(l.top_bar_shortcut),
              subtitle: Text(l.top_bar_shortcut_description),
              trailing: Text(bottomNavLabel(context, shortcut)),
              onTap: _chooseShortcut,
            ),
            ListTile(
              leading: const Icon(PhosphorIconsRegular.clockCounterClockwise),
              title: Text(l.return_to_first_tab),
              subtitle: Text(l.return_to_first_tab_description),
              trailing: Text(_returnLabel(_returnMinutes)),
              onTap: _chooseReturnTime,
            ),
            const Divider(),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 8, 16, 8),
              child: Text(
                '${l.bottom_bar_order_description(bottomBarPinnedCount)} ${l.bottom_bar_hide_description}',
                style: muted,
              ),
            ),
          ],
        ),
        footer: Padding(
          padding: const EdgeInsets.all(16),
          child: ElevatedButton(
            onPressed: () => setState(() {
              _order = List.of(defaultBottomBarOrder);
              _hidden = defaultBottomBarHidden.toSet();
              _shortcut = defaultTopBarShortcut;
              _returnMinutes = 0;
            }),
            child: Text(l.reset_to_default),
          ),
        ),
        itemCount: _order.length,
        itemBuilder: (context, index) => _pageTile(index),
        onReorderItem: (from, to) => setState(() => _order.insert(to, _order.removeAt(from))),
      ),
    );
  }
}
