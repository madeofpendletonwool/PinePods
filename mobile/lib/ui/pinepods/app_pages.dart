import 'package:flutter/material.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/bloc/ui/pager_bloc.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/services/ask/ask_service.dart';
import 'package:pinepods_mobile/ui/library/downloads.dart';
import 'package:pinepods_mobile/ui/pinepods/ask.dart';
import 'package:pinepods_mobile/ui/pinepods/episode_search.dart';
import 'package:pinepods_mobile/ui/pinepods/feed.dart';
import 'package:pinepods_mobile/ui/pinepods/history.dart';
import 'package:pinepods_mobile/ui/pinepods/home.dart';
import 'package:pinepods_mobile/ui/pinepods/inbox.dart';
import 'package:pinepods_mobile/ui/pinepods/listening_notes.dart';
import 'package:pinepods_mobile/ui/pinepods/people/followed_people.dart';
import 'package:pinepods_mobile/ui/pinepods/playlists.dart';
import 'package:pinepods_mobile/ui/pinepods/podcasts.dart';
import 'package:pinepods_mobile/ui/pinepods/queue.dart';
import 'package:pinepods_mobile/ui/pinepods/saved.dart';
import 'package:pinepods_mobile/ui/pinepods/user_stats.dart';
import 'package:pinepods_mobile/ui/settings/settings.dart';
import 'package:pinepods_mobile/ui/widgets/pinepods_bottom_nav.dart';
import 'package:provider/provider.dart';

/// Every page the top bar's button can open: the bottom bar's, and pages of their own.
const List<String> topBarShortcutPages = [
  ...defaultBottomBarOrder, 'Notes', 'Ask', 'Stats', 'Settings', // i18n-ignore
];

/// Asking needs a server with a language model.
bool appPageAvailable(String page) =>
    topBarShortcutPages.contains(page) && (page != 'Ask' || AskService.instance.feature.value.ready);

/// A bottom bar page, as a sliver.
Widget tabPage(String page) => switch (page) {
      'Feed' => const PinepodsFeed(),
      'Inbox' => const PinepodsInbox(),
      'Queue' => const PinepodsQueue(),
      'Saved' => const PinepodsSaved(),
      'Podcasts' => const PinepodsPodcasts(),
      'People' => const PinepodsPeople(),
      'Downloads' => const Downloads(),
      'History' => const PinepodsHistory(),
      'Playlists' => const PinepodsPlaylists(),
      'Search' => const EpisodeSearchPage(),
      _ => const PinepodsHome(),
    };

/// Goes to a page's tab, or opens the page on top if it isn't in the bottom bar.
void openAppPage(BuildContext context, String page) {
  final tab = Provider.of<SettingsBloc>(context, listen: false).currentSettings.bottomBarPages.indexOf(page);
  if (tab >= 0) {
    Provider.of<PagerBloc>(context, listen: false).changePage(tab);
    return;
  }
  pushAppPage(context, page);
}

/// Opens a page on top, with a back button, even if it has a tab.
Future<void> pushAppPage(BuildContext context, String page) {
  if (page == 'Settings') {
    return Navigator.of(context, rootNavigator: true).push(MaterialPageRoute<void>(
      fullscreenDialog: true,
      settings: const RouteSettings(name: 'settings'),
      builder: (_) => const Settings(),
    ));
  }
  return Navigator.push(
    context,
    MaterialPageRoute<void>(
      settings: RouteSettings(name: page.toLowerCase()),
      builder: (context) => switch (page) {
        'Notes' => const ListeningNotesPage(),
        'Ask' => const AskPage(),
        'Stats' => const PinepodsUserStats(),
        _ => Scaffold(
            appBar: AppBar(title: Text(bottomNavLabel(context, page))),
            body: CustomScrollView(slivers: [tabPage(page)]),
          ),
      },
    ),
  );
}

/// The top bar's button: the queue, or the page chosen in its place.
class TopBarShortcut extends StatelessWidget {
  const TopBarShortcut({super.key});

  @override
  Widget build(BuildContext context) {
    final bloc = Provider.of<SettingsBloc>(context, listen: false);
    return StreamBuilder<AppSettings>(
      stream: bloc.settings,
      builder: (context, snapshot) => ValueListenableBuilder(
        valueListenable: AskService.instance.feature,
        builder: (context, _, _) {
          final chosen = (snapshot.data ?? bloc.currentSettings).topBarShortcut;
          final page = appPageAvailable(chosen) ? chosen : defaultTopBarShortcut;
          return IconButton(
            tooltip: bottomNavLabel(context, page),
            icon: Icon(bottomNavIcon(page)),
            onPressed: () => openAppPage(context, page),
          );
        },
      ),
    );
  }
}
