// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

import 'dart:async';
import 'dart:math' as math;

import 'package:pinepods_mobile/services/network/server_connection.dart';
import 'package:pinepods_mobile/ui/settings/server_addresses_section.dart';
import 'package:pinepods_mobile/ui/podcast/remote_devices_button.dart';
import 'package:pinepods_mobile/api/podcast/mobile_podcast_api.dart';
import 'package:pinepods_mobile/api/podcast/podcast_api.dart';
import 'package:pinepods_mobile/bloc/podcast/audio_bloc.dart';
import 'package:pinepods_mobile/bloc/podcast/episode_bloc.dart';
import 'package:pinepods_mobile/bloc/podcast/podcast_bloc.dart';
import 'package:pinepods_mobile/bloc/podcast/queue_bloc.dart';
import 'package:pinepods_mobile/bloc/search/search_bloc.dart';
import 'package:pinepods_mobile/bloc/settings/settings_bloc.dart';
import 'package:pinepods_mobile/bloc/ui/pager_bloc.dart';
import 'package:pinepods_mobile/core/environment.dart';
import 'package:pinepods_mobile/core/tab_return.dart';
import 'package:pinepods_mobile/entities/app_settings.dart';
import 'package:pinepods_mobile/entities/feed.dart';
import 'package:pinepods_mobile/entities/podcast.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/l10n/app_locale.dart';
import 'package:intl/intl.dart';
import 'package:pinepods_mobile/services/language/account_language.dart';
import 'package:pinepods_mobile/navigation/navigation_route_observer.dart';
import 'package:pinepods_mobile/repository/repository.dart';
import 'package:pinepods_mobile/repository/sembast/sembast_repository.dart';
import 'dart:io';
import 'package:pinepods_mobile/services/audio/audio_player_service.dart';
import 'package:pinepods_mobile/services/audio/native_audio_player_service.dart';
import 'package:pinepods_mobile/services/audio/open_player_requests.dart';
import 'package:pinepods_mobile/services/download/download_service.dart';
import 'package:pinepods_mobile/services/download/mobile_download_manager.dart';
import 'package:pinepods_mobile/services/download/mobile_download_service.dart';
import 'package:pinepods_mobile/services/download/download_device.dart';
import 'package:pinepods_mobile/services/download/phone_downloads.dart';
import 'package:pinepods_mobile/ui/pinepods/download_centre.dart';
import 'package:pinepods_mobile/ui/utils/download_text.dart';
import 'package:pinepods_mobile/ui/utils/local_download_utils.dart';
import 'package:pinepods_mobile/ui/widgets/download_status_bar.dart';
import 'package:pinepods_mobile/services/podcast/mobile_podcast_service.dart';
import 'package:pinepods_mobile/services/podcast/podcast_service.dart';
import 'package:pinepods_mobile/services/network/connectivity_service.dart';
import 'package:pinepods_mobile/services/nowplaying/nowplaying_service.dart';
import 'package:pinepods_mobile/services/offline/offline_action_queue.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_audio_service.dart';
import 'package:pinepods_mobile/services/pinepods/oidc_service.dart';
import 'package:pinepods_mobile/services/pinepods/login_service.dart';
import 'package:pinepods_mobile/services/ask/ask_service.dart';
import 'package:pinepods_mobile/services/plugins/plugin_service.dart';
import 'package:pinepods_mobile/services/pinepods/server_features.dart';
import 'package:pinepods_mobile/services/auth_notifier.dart';
import 'package:pinepods_mobile/services/carplay/carplay_service.dart';
import 'package:pinepods_mobile/services/settings/mobile_settings_service.dart';
import 'package:pinepods_mobile/ui/library/library.dart';
import 'package:pinepods_mobile/ui/podcast/mini_player.dart';
import 'package:pinepods_mobile/ui/podcast/now_playing.dart';
import 'package:pinepods_mobile/ui/podcast/podcast_details.dart';
import 'package:pinepods_mobile/ui/tab_navigator.dart';
import 'package:pinepods_mobile/ui/search/search.dart';
import 'package:pinepods_mobile/ui/pinepods/search.dart';
import 'package:pinepods_mobile/ui/settings/settings.dart';
import 'package:pinepods_mobile/ui/themes.dart';
import 'package:pinepods_mobile/ui/widgets/action_text.dart';
import 'package:pinepods_mobile/ui/widgets/layout_selector.dart';
import 'package:pinepods_mobile/ui/widgets/pinepods_bottom_nav.dart';
import 'package:pinepods_mobile/ui/widgets/search_slide_route.dart';
import 'package:pinepods_mobile/ui/pinepods/app_pages.dart';
import 'package:pinepods_mobile/ui/pinepods/ask.dart';
import 'package:pinepods_mobile/ui/pinepods/listening_notes.dart';
import 'package:pinepods_mobile/ui/auth/auth_wrapper.dart';
import 'package:pinepods_mobile/ui/pinepods/user_stats.dart';
import 'package:pinepods_mobile/ui/pinepods/podcast_details.dart';
import 'package:pinepods_mobile/entities/pinepods_search.dart';
import 'package:pinepods_mobile/services/pinepods/pinepods_service.dart';
import 'package:pinepods_mobile/services/podcast/mobile_podcast_service.dart';
import 'package:pinepods_mobile/api/podcast/mobile_podcast_api.dart';
import 'package:app_links/app_links.dart';
import 'package:crypto/crypto.dart';
import 'dart:convert';
import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_dialogs/flutter_dialogs.dart';
import 'package:flutter_localizations/flutter_localizations.dart';
import 'package:logging/logging.dart';
import 'package:provider/provider.dart';
import 'package:url_launcher/url_launcher.dart';
import 'package:pinepods_mobile/services/auto_download/download_cleanup_service.dart';
import 'package:pinepods_mobile/services/global_services.dart';
import 'package:pinepods_mobile/services/inbox_badge.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';

var theme = Themes.lightTheme().themeData;

/// PinePods is a Podcast player. You can search and subscribe to podcasts,
/// download and stream episodes and view the latest podcast charts.
// ignore: must_be_immutable
class PinepodsPodcastApp extends StatefulWidget {
  final Repository repository;
  late PodcastApi podcastApi;
  late DownloadService downloadService;
  late AudioPlayerService audioPlayerService;
  PodcastService? podcastService;
  SettingsBloc? settingsBloc;
  MobileSettingsService mobileSettingsService;
  List<int> certificateAuthorityBytes;
  late PinepodsAudioService pinepodsAudioService;
  late PinepodsService pinepodsService;
  late OfflineActionQueue offlineActionQueue;
  late NowPlayingService nowPlayingService;
  CarPlayService? carPlayService;

  PinepodsPodcastApp({super.key, required this.mobileSettingsService, required this.certificateAuthorityBytes})
    : repository = SembastRepository() {
    podcastApi = MobilePodcastApi();

    podcastService = MobilePodcastService(
      api: podcastApi,
      repository: repository,
      settingsService: mobileSettingsService,
    );

    assert(podcastService != null);

    downloadService = MobileDownloadService(
      repository: repository,
      downloadManager: MobileDownloaderManager(),
      podcastService: podcastService!,
    );

    PhoneDownloads.instance = _phoneDownloads();

    // Use the native audio player on all platforms (ExoPlayer on Android,
    // AVPlayer on iOS).
    audioPlayerService = NativeAudioPlayerService(repository: repository, settingsService: mobileSettingsService);

    settingsBloc = SettingsBloc(mobileSettingsService);

    // Create and connect PinepodsAudioService for listen duration tracking
    pinepodsService = PinepodsService();
    pinepodsAudioService = PinepodsAudioService(audioPlayerService!, pinepodsService, settingsBloc!);

    // Connect the services for listen duration recording
    if (audioPlayerService is NativeAudioPlayerService) {
      (audioPlayerService as NativeAudioPlayerService).setPinepodsAudioService(pinepodsAudioService);
    }

    // Offline outbox: durably queues episode interactions and syncs them when
    // online. Interaction recording in the audio service routes through it.
    offlineActionQueue = OfflineActionQueue(
      repository: repository,
      pinepodsService: pinepodsService,
      settingsService: mobileSettingsService,
    );
    pinepodsAudioService.setActionQueue(offlineActionQueue);
    offlineActionQueue.start();

    // Cross-device now-playing awareness + remote control (best-effort socket).
    // The audio service reports over it on its playback tick; inbound remote
    // commands are applied to the local, authoritative player.
    nowPlayingService = NowPlayingService(
      audioPlayerService: audioPlayerService,
      pinepodsService: pinepodsService,
      pinepodsAudioService: pinepodsAudioService,
    );
    pinepodsAudioService.setNowPlayingService(nowPlayingService);

    // Initialize global services for app-wide access
    GlobalServices.initialize(
      pinepodsAudioService: pinepodsAudioService,
      pinepodsService: pinepodsService,
      offlineActionQueue: offlineActionQueue,
      nowPlayingService: nowPlayingService,
    );

    // Initialize CarPlay service for iOS
    if (Platform.isIOS) {
      carPlayService = CarPlayService(
        repository: repository,
        settingsService: mobileSettingsService,
        audioPlayerService: audioPlayerService,
      );
      carPlayService!.setPinepodsService(pinepodsService);
    }

    podcastApi.addClientAuthorityBytes(certificateAuthorityBytes);
  }

  PhoneDownloads _phoneDownloads() => PhoneDownloads(
        repository: repository,
        service: downloadService,
        settings: () => settingsBloc!.currentSettings,
        networkChanges: DownloadDevice.networkChanges,
        serverReachable: () => !ConnectivityService.instance.isOffline,
        serverUrl: (episode) => ConnectivityService.instance.isOffline && !episode.isYoutube
            ? null
            : LocalDownloadUtils.resolveServerDownloadUrl(settingsBloc!.currentSettings, episode),
        refreshEpisode: (episode) async {
          final userId = settingsBloc!.currentSettings.pinepodsUserId;
          return userId == null
              ? null
              : await pinepodsService.getEpisodeMetadata(episode.episodeId, userId, isYoutube: episode.isYoutube);
        },
        onPhoneChanged: LocalDownloadUtils.setLocalDownloadStatus,
        onArrived: DownloadCleanupService.recordDownload,
        onUnwanted: DownloadCleanupService.dontFetchAgain,
      )..describe = describeDownloads;

  @override
  PinepodsPodcastAppState createState() => PinepodsPodcastAppState();
}

class PinepodsPodcastAppState extends State<PinepodsPodcastApp> {
  late AppSettings _themeSettings;

  /// Explicit UI language code, or empty to follow the device.
  String _language = '';

  /// The account the language was last synced for, so it's fetched once.
  String? _languageSyncedFor;

  @override
  void initState() {
    super.initState();

    /// Listen to theme change events from settings.
    widget.settingsBloc!.settings.listen((event) {
      setState(() {
        _themeSettings = event;
        _language = event.language;
      });
      _syncAccountLanguage(event);
      _syncServerFeatures(event);
      _syncPhoneDownloads(event);

      // Keep the now-playing socket in step with auth state. connect() is
      // idempotent (a no-op when already connected to the same session), so
      // this safely covers both app-start-already-logged-in and fresh login;
      // it drops the socket on logout. Best-effort — never blocks the UI.
      _syncNowPlayingConnection(event);
    });

    _themeSettings = widget.settingsBloc!.currentSettings;
    _language = widget.settingsBloc!.currentSettings.language;
    // Services built before the first frame (CarPlay) read L.current.
    L.current = lookupAppLocalizations(
        resolveAppLocale(_language, WidgetsBinding.instance.platformDispatcher.locales));
    _syncAccountLanguage(widget.settingsBloc!.currentSettings);
    _syncServerFeatures(widget.settingsBloc!.currentSettings);

    unawaited(PhoneDownloads.instance?.start());

    // Cover the already-authenticated cold-start case (the settings stream may
    // not re-emit before the user starts playing).
    _syncNowPlayingConnection(widget.settingsBloc!.currentSettings);
  }

  String? _downloadsAccount;

  void _syncPhoneDownloads(AppSettings settings) {
    final account = '${settings.pinepodsServer}|${settings.pinepodsUserId}';
    if (_downloadsAccount == account) return;
    _downloadsAccount = account;
    unawaited(PhoneDownloads.instance?.accountChanged());
  }

  String? _featuresSyncedFor;

  /// Learn what the server has turned on (search, PodPeopleDB) once per sign-in.
  void _syncServerFeatures(AppSettings settings) {
    final account = '${settings.pinepodsServer}|${settings.pinepodsApiKey}';
    if (_featuresSyncedFor == account) return;
    _featuresSyncedFor = account;
    ServerFeatures.refresh(settings.pinepodsServer, settings.pinepodsApiKey);
    unawaited(AskService.instance.signIn(settings.pinepodsServer, settings.pinepodsApiKey));
    PluginService.instance.signIn(settings.pinepodsServer, settings.pinepodsApiKey);
    unawaited(InboxBadge.instance.syncAccount(settings.pinepodsServer, settings.pinepodsApiKey));
  }

  /// Adopt the account's language, as the web app does, when the user chose
  /// one there. An account left on the server default keeps this device's
  /// choice (or the device language).
  Future<void> _syncAccountLanguage(AppSettings settings) async {
    final server = settings.pinepodsServer;
    final apiKey = settings.pinepodsApiKey;
    final userId = settings.pinepodsUserId;
    if (server == null || server.isEmpty || apiKey == null || apiKey.isEmpty || userId == null) {
      _languageSyncedFor = null;
      return;
    }
    final account = '$server|$userId';
    if (_languageSyncedFor == account) return;
    _languageSyncedFor = account;
    unawaited(widget.settingsBloc!.syncAutoPlayQueue());
    final explicit = await AccountLanguage.fetchExplicit(server: server, apiKey: apiKey, userId: userId);
    if (explicit != null && explicit != widget.settingsBloc!.currentSettings.language) {
      widget.settingsBloc!.setLanguage(explicit);
    }
  }

  /// Keeps [L.current] and intl's date/number formatting on the UI locale.
  void _applyLocale(BuildContext context) {
    final strings = AppLocalizations.of(context);
    if (strings != null) L.current = strings;
    final locale = Localizations.localeOf(context);
    final code = languageCodeForLocale(locale) ?? 'en';
    final intlCode = switch (code) {
      'zh-Hans' => 'zh',
      'zh-Hant' => 'zh_TW',
      _ => code.replaceAll('-', '_'),
    };
    Intl.defaultLocale = DateFormat.localeExists(intlCode)
        ? intlCode
        : DateFormat.localeExists(locale.languageCode)
            ? locale.languageCode
            : 'en';
  }

  /// Open or close the now-playing socket to match the current auth state.
  void _syncNowPlayingConnection(AppSettings settings) {
    final server = settings.pinepodsServer;
    final apiKey = settings.pinepodsApiKey;
    final userId = settings.pinepodsUserId;
    if (server != null && server.isNotEmpty && apiKey != null && apiKey.isNotEmpty && userId != null) {
      widget.nowPlayingService.connect(server: server, apiKey: apiKey, userId: userId);
    } else {
      widget.nowPlayingService.disconnect();
    }
  }

  @override
  Widget build(BuildContext context) {
    return MultiProvider(
      providers: [
        Provider<SearchBloc>(
          create: (_) => SearchBloc(podcastService: widget.podcastService!),
          dispose: (_, value) => value.dispose(),
        ),
        Provider<EpisodeBloc>(
          create: (_) =>
              EpisodeBloc(podcastService: widget.podcastService!, audioPlayerService: widget.audioPlayerService),
          dispose: (_, value) => value.dispose(),
        ),
        Provider<PodcastBloc>(
          create: (_) => PodcastBloc(
            podcastService: widget.podcastService!,
            audioPlayerService: widget.audioPlayerService,
            downloadService: widget.downloadService,
            settingsService: widget.mobileSettingsService,
          ),
          dispose: (_, value) => value.dispose(),
        ),
        Provider<PagerBloc>(create: (_) => PagerBloc(), dispose: (_, value) => value.dispose()),
        Provider<AudioBloc>(
          create: (_) => AudioBloc(audioPlayerService: widget.audioPlayerService),
          dispose: (_, value) => value.dispose(),
        ),
        // Owned by the app widget (created once in its constructor), so it must
        // outlive this subtree; disposing it here would leave a remounted tree
        // holding a closed bloc.
        Provider<SettingsBloc?>.value(value: widget.settingsBloc),
        Provider<QueueBloc>(
          create: (_) =>
              QueueBloc(audioPlayerService: widget.audioPlayerService, podcastService: widget.podcastService!),
          dispose: (_, value) => value.dispose(),
        ),
        Provider<AudioPlayerService>(create: (_) => widget.audioPlayerService),
        Provider<PodcastService>(create: (_) => widget.podcastService!),
        // App-wide offline/reachability state (#935). Singleton so the audio
        // service and other non-widget code can consult it too.
        ChangeNotifierProvider<ConnectivityService>.value(value: ConnectivityService.instance),
      ],
      child: MaterialApp(
        debugShowCheckedModeBanner: false,
        showSemanticsDebugger: false,
        title: 'Pinepods Podcast Client', // i18n-ignore
        navigatorObservers: [NavigationRouteObserver()],
        localizationsDelegates: const <LocalizationsDelegate<Object>>[
          AppLocalizations.delegate,
          GlobalMaterialLocalizations.delegate,
          GlobalWidgetsLocalizations.delegate,
          GlobalCupertinoLocalizations.delegate,
        ],
        supportedLocales: AppLocalizations.supportedLocales,
        locale: _language.isEmpty ? null : localeForLanguageCode(_language),
        localeListResolutionCallback: (locales, supported) => resolveAppLocale(null, locales),
        // With both themes given, Flutter follows the device's light/dark mode live.
        theme: ThemeRegistry.getThemeData(
            _themeSettings.matchSystemTheme ? ThemeRegistry.lightKey(_themeSettings) : _themeSettings.theme),
        darkTheme: _themeSettings.matchSystemTheme
            ? ThemeRegistry.getThemeData(ThemeRegistry.darkKey(_themeSettings))
            : null,
        themeMode: _themeSettings.matchSystemTheme ? ThemeMode.system : ThemeMode.light,
        builder: (context, child) {
          _applyLocale(context);
          // Wrap with AccessibilityTools(child: ...) to enable the accessibility checker.
          return child!;
        },
        home: const AuthWrapper(child: PinepodsHomePage(title: 'PinePods Podcast Player')), // i18n-ignore
      ),
    );
  }
}

class PinepodsHomePage extends StatefulWidget {
  final String? title;
  final bool topBarVisible;

  /// Tells how long the app was away; tests set their own.
  final DateTime Function() clock;

  const PinepodsHomePage({super.key, this.title, this.topBarVisible = true, this.clock = DateTime.now});

  @override
  State<PinepodsHomePage> createState() => _PinepodsHomePageState();
}

class _PinepodsHomePageState extends State<PinepodsHomePage> with WidgetsBindingObserver {
  StreamSubscription<Uri>? deepLinkSubscription;

  GlobalKey<NavigatorState> get _tabNavigatorKey => tabNavigatorKey;
  final HeroController _heroController = MaterialApp.createMaterialHeroController();
  final _TabDepthObserver _tabDepth = _TabDepthObserver();
  StreamSubscription<int>? _pageSub;

  final log = Logger('_PinepodsHomePageState');
  bool handledInitialLink = false;

  /// Kept for [dispose], which can't look it up any more.
  late final AudioBloc _audioBloc;

  /// When the app went to the background; null while it's in front.
  DateTime? _leftAt;

  /// A link or a notification chose the page since the app was left.
  bool _openedFromOutside = false;

  /// The widget or the playback notification was tapped while the app was away.
  bool _playerRequested = false;

  /// Whether something was open below the player such a tap opened. Null without that
  /// player, or once the app is left with it: from then on it counts as open itself.
  bool? _openBelowPlayer;
  Widget? library;

  @override
  void initState() {
    super.initState();

    final audioBloc = _audioBloc = Provider.of<AudioBloc>(context, listen: false);

    WidgetsBinding.instance.addObserver(this);
    _askCheck = Timer.periodic(const Duration(minutes: 1), (_) {
      if (WidgetsBinding.instance.lifecycleState == AppLifecycleState.resumed) AskService.instance.checkIfShowing();
    });

    audioBloc.transitionLifecycleState(LifecycleState.resume);

    /// Handle deep links
    _setupLinkListener();

    /// Start proactive offline detection and, if the server is unreachable at
    /// launch, land on the Downloads tab so on-device episodes are immediately
    /// browsable/playable instead of stranding the user on the (server-backed)
    /// Home tab (#935).
    _initConnectivityAndOfflineLanding();
    ServerConnection.instance.addListener(_onServerConnectionChanged);
    WidgetsBinding.instance.addPostFrameCallback((_) => _onServerConnectionChanged());
    unawaited(_openDownloadsFromNotification());
    unawaited(OpenPlayerRequests.listen(_onPlayerRequested));
  }

  /// The tap arrives just before the app is back in front. The tab below is settled
  /// first then, see [didChangeAppLifecycleState].
  void _onPlayerRequested() {
    if (_leftAt != null) {
      _playerRequested = true;
    } else {
      _openPlayer();
    }
  }

  /// Opens the player on top of whatever is open, unless it's there already or has
  /// nothing to show (the app doesn't reload the last episode when it starts).
  void _openPlayer() {
    if (!mounted || _openBelowPlayer != null || isNowPlayingOpen) return;
    if (!MiniPlayer.isVisible(_audioBloc.playingState?.valueOrNull, _audioBloc.nowPlaying?.valueOrNull)) return;
    _openBelowPlayer = _somethingOpen;
    unawaited(showNowPlaying(context).whenComplete(() => _openBelowPlayer = null));
  }

  Future<void> _openDownloadsFromNotification() async {
    void open() {
      _openedFromOutside = true;
      openDownloadCentre(tabNavigatorKey.currentContext);
    }

    DownloadDevice.onNotificationTapped(open);
    if (await DownloadDevice.openedFromNotification() && mounted) open();
  }

  bool _askedToConfirmServer = false;
  Timer? _askCheck;

  /// Neither server address could be confirmed as the user's own, so nothing loads
  /// until they decide. Say so once rather than looking merely offline.
  void _onServerConnectionChanged() {
    final connection = ServerConnection.instance;
    if (connection.activeAddress != null) _askedToConfirmServer = false;
    if (!mounted || _askedToConfirmServer || !connection.needsConfirmation) return;
    _askedToConfirmServer = true;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(
      content: Text(L.of(context)!.server_needs_confirmation),
      duration: const Duration(seconds: 10),
      action: SnackBarAction(
        label: L.of(context)!.review,
        onPressed: () => Navigator.of(context).push(MaterialPageRoute<void>(
          builder: (_) => const ServerAddressesPage(),
        )),
      ),
    ));
  }

  void _initConnectivityAndOfflineLanding() {
    final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
    ConnectivityService.instance.init(() => settingsBloc.currentSettings.pinepodsServer).then((_) {
      if (!mounted) return;
      if (ConnectivityService.instance.isOffline) {
        _openDownloadsTab();
      }
    });
  }

  /// Switch the bottom-nav selection to the Downloads tab, if the user has it
  /// enabled. No-op when Downloads isn't in the bar.
  void _openDownloadsTab() {
    final pager = Provider.of<PagerBloc>(context, listen: false);
    final order = Provider.of<SettingsBloc>(context, listen: false).currentSettings.bottomBarPages;
    final idx = order.indexOf('Downloads');
    if (idx >= 0) {
      pager.changePage(idx);
    }
  }

  /// We listen to external links from outside the app. For example, someone may navigate
  /// to a web page that supports 'Open with Pinepods'.
  void _setupLinkListener() async {
    print('Deep Link: Setting up link listener...');
    final appLinks = AppLinks(); // AppLinks is singleton

    // Handle initial link if app was launched by one (cold start)
    try {
      final initialUri = await appLinks.getInitialLink();
      if (initialUri != null) {
        print('Deep Link: App launched with initial link: ${initialUri.scheme}://${initialUri.host}${initialUri.path}');
        _handleLinkEvent(initialUri);
      } else {
        print('Deep Link: No initial link found');
      }
    } catch (e) {
      print('Deep Link: Error getting initial link: $e');
    }

    // Subscribe to all events (further links while app is running)
    print('Deep Link: Setting up stream listener...');
    deepLinkSubscription = appLinks.uriLinkStream.listen(
      (uri) {
        print('Deep Link: App received link while running: ${uri.scheme}://${uri.host}${uri.path}');
        _openedFromOutside = true;
        _handleLinkEvent(uri);
      },
      onError: (err) {
        print('Deep Link: Stream error: $err');
      },
    );

    print('Deep Link: Link listener setup complete');
  }

  /// This method handles the actual link supplied from [uni_links], either
  /// at app startup or during running.
  void _handleLinkEvent(Uri uri) async {
    print('Deep Link: Received link: ${uri.scheme}://${uri.host}${uri.path}');
    // Not the query: an auth callback carries an API key.
    print('Deep Link: Scheme: ${uri.scheme}, Host: ${uri.host}, Path: ${uri.path}');

    // Handle OIDC authentication callback - be more flexible with path matching
    if (uri.scheme == 'pinepods' && uri.host == 'auth') {
      print('Deep Link: OIDC callback detected (flexible match)');
      await _handleOidcCallback(uri);
      return;
    }

    // Handle OIDC authentication callback - strict match
    if (uri.scheme == 'pinepods' && uri.host == 'auth' && uri.path == '/callback') {
      print('Deep Link: OIDC callback detected (strict match)');
      await _handleOidcCallback(uri);
      return;
    }

    // Handle podcast subscription links
    if ((uri.scheme == 'pinepods-subscribe' || uri.scheme == 'https') &&
        (uri.query.startsWith('uri=') || uri.query.startsWith('url='))) {
      var path = uri.query.substring(4);
      var loadPodcastBloc = Provider.of<PodcastBloc>(context, listen: false);
      var routeName = NavigationRouteObserver().top!.settings.name;

      /// If we are currently on the podcast details page, we can simply request (via
      /// the BLoC) that we load this new URL. If not, we pop the stack until we are
      /// back at root and then load the podcast details page.
      if (routeName != null && routeName == 'podcastdetails') {
        loadPodcastBloc.load(Feed(podcast: Podcast.fromUrl(url: path), backgroundFresh: false, silently: false));
      } else {
        /// Pop back to route.
        Navigator.of(context).popUntil((route) {
          var currentRouteName = NavigationRouteObserver().top!.settings.name;

          return currentRouteName == null || currentRouteName == '' || currentRouteName == '/';
        });

        /// Once we have reached the root route, push podcast details.
        await Navigator.push(
          context,
          MaterialPageRoute<void>(
            fullscreenDialog: true,
            settings: const RouteSettings(name: 'podcastdetails'),
            builder: (context) => PodcastDetails(Podcast.fromUrl(url: path), loadPodcastBloc),
          ),
        );
      }
    }
  }

  /// Handle OIDC authentication callback
  Future<void> _handleOidcCallback(Uri uri) async {
    try {
      // Parse the callback result
      final callbackResult = OidcService.parseCallback(uri.toString());

      // Only finish a login this app started: a link carrying someone else's key would sign
      // the app into their account. The auth session normally handles the callback itself.
      if (!OidcService.takePendingState(callbackResult.state)) {
        print('OIDC Callback: ignoring a callback for no login in progress');
        return;
      }

      if (!callbackResult.isSuccess) {
        print('OIDC Callback: Authentication failed: ${callbackResult.error}');
        if (context.mounted) {
          ScaffoldMessenger.of(context).showSnackBar(
            SnackBar(content: Text(L.of(context)!.oidc_authentication_failed(callbackResult.error ?? '')), backgroundColor: Colors.red),
          );
        }
        return;
      }

      // Check if we have an API key directly from the callback
      if (callbackResult.hasApiKey) {
        print('OIDC Callback: Found API key in callback, completing login');
        await _completeOidcLogin(callbackResult.apiKey!);
      } else {
        print('OIDC Callback: No API key found, traditional OAuth flow not implemented yet');
        if (context.mounted) {
          ScaffoldMessenger.of(context).showSnackBar(
            SnackBar(
              content: Text(L.of(context)!.oidc_callback_no_api_key),
              backgroundColor: Colors.orange,
            ),
          );
        }
      }
    } catch (e) {
      print('OIDC Callback: Error processing callback: $e');
      if (context.mounted) {
        ScaffoldMessenger.of(
          context,
        ).showSnackBar(SnackBar(content: Text(L.current.error_processing_oidc_callback(e.toString())), backgroundColor: Colors.red));
      }
    }
  }

  /// Complete OIDC login with the provided API key
  Future<void> _completeOidcLogin(String apiKey) async {
    try {
      print('OIDC Callback: Completing login with API key');

      // We need to get the server URL - we can get it from the current settings
      // since the user would have entered it during the initial OIDC flow
      final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
      final settings = settingsBloc.currentSettings;

      // Check if we have a server URL from a previous attempt
      String? serverUrl = settings.pinepodsServer;

      if (serverUrl == null || serverUrl.isEmpty) {
        throw Exception('No server URL available for OIDC completion');
      }

      // Verify the API key works and get user details
      // Verify API key
      final isValidKey = await PinepodsLoginService.verifyApiKey(serverUrl, apiKey);
      if (!isValidKey) {
        throw Exception('API key verification failed');
      }

      // Get user ID
      final userId = await PinepodsLoginService.getUserId(serverUrl, apiKey);
      if (userId == null) {
        throw Exception('Failed to get user ID');
      }

      // Get user details
      final userDetails = await PinepodsLoginService.getUserDetails(serverUrl, apiKey, userId);
      if (userDetails == null) {
        throw Exception('Failed to get user details');
      }

      // Save the authentication details
      settingsBloc.setPinepodsServer(serverUrl);
      settingsBloc.setPinepodsApiKey(apiKey);
      settingsBloc.setPinepodsUserId(userId);

      // Set additional user details if available
      if (userDetails.username != null) {
        settingsBloc.setPinepodsUsername(userDetails.username!);
      }
      if (userDetails.email != null) {
        settingsBloc.setPinepodsEmail(userDetails.email!);
      }
      settingsBloc.setPinepodsUseGravatar(userDetails.useGravatar);

      // Fetch theme from server
      await settingsBloc.fetchThemeFromServer();

      print('OIDC Callback: Login completed successfully');

      if (context.mounted) {
        ScaffoldMessenger.of(
          context,
        ).showSnackBar(SnackBar(content: Text(L.current.oidc_authentication_successful), backgroundColor: Colors.green));

        // Log current settings state for debugging
        final currentSettings = settingsBloc.currentSettings;
        print('OIDC Callback: Current settings after update:');
        print('  Server: ${currentSettings.pinepodsServer}');
        print('  API Key: ${currentSettings.pinepodsApiKey != null ? '[SET]' : '[NOT SET]'}');
        print('  User ID: ${currentSettings.pinepodsUserId}');
        print('  Username: ${currentSettings.pinepodsUsername}');

        // Notify login success globally
        AuthNotifier.notifyLoginSuccess();
      }
    } catch (e) {
      print('OIDC Callback: Error completing login: $e');
      if (context.mounted) {
        ScaffoldMessenger.of(
          context,
        ).showSnackBar(SnackBar(content: Text(L.current.failed_to_complete_oidc_login(e.toString())), backgroundColor: Colors.red));
      }
    }
  }

  @override
  void dispose() {
    _audioBloc.transitionLifecycleState(LifecycleState.pause);

    OpenPlayerRequests.stop();
    deepLinkSubscription?.cancel();
    _pageSub?.cancel();
    _askCheck?.cancel();
    _tabDepth.atRoot.dispose();

    ServerConnection.instance.removeListener(_onServerConnectionChanged);
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) async {
    print('Deep Link: App lifecycle state changed to: $state');
    final audioBloc = Provider.of<AudioBloc>(context, listen: false);

    switch (state) {
      case AppLifecycleState.resumed:
        print('Deep Link: App resumed - checking for pending deep links...');
        final leftAt = _leftAt;
        final resumedAt = widget.clock();
        _leftAt = null;
        final openPlayer = _playerRequested;
        _playerRequested = false;
        audioBloc.transitionLifecycleState(LifecycleState.resume);
        GlobalServices.nowPlayingService?.setVisible(true);
        PhoneDownloads.instance?.setForeground(true);

        // A suspended app can miss the connectivity event that normally drains
        // the outbox, so retry whenever we come back to the foreground.
        GlobalServices.offlineActionQueue?.flush();
        // The same goes for whether the server can be reached (#935).
        final connectivity = ConnectivityService.instance.refresh();

        final settings = Provider.of<SettingsBloc>(context, listen: false).currentSettings;
        ServerFeatures.refresh(settings.pinepodsServer, settings.pinepodsApiKey);
        unawaited(AskService.instance.refresh());
        unawaited(InboxBadge.instance.refresh());
        DownloadCleanupService.run(
          context: context,
          pinepodsService: GlobalServices.pinepodsService,
          userId: settings.pinepodsUserId,
        );

        // Check for any pending deep links when app resumes
        try {
          final appLinks = AppLinks();
          final initialUri = await appLinks.getInitialLink();
          if (initialUri != null) {
            print('Deep Link: Found pending link on resume: ${initialUri.scheme}://${initialUri.host}${initialUri.path}');
            _handleLinkEvent(initialUri);
          }
        } catch (e) {
          print('Deep Link: Error checking for pending links on resume: $e');
        }
        // After the links, so a page one of them opened stays.
        if (mounted) unawaited(_returnToFirstTab(leftAt, resumedAt, connectivity));
        // On top of the tab that was just chosen, unless the app was left again.
        if (openPlayer && _leftAt == null) _openPlayer();
        break;
      case AppLifecycleState.paused:
        print('Deep Link: App paused');
        // It can pause twice without coming to the front in between.
        if (_leftAt == null) {
          _leftAt = widget.clock();
          _openedFromOutside = false;
        }
        _playerRequested = false;
        _openBelowPlayer = null;
        audioBloc.transitionLifecycleState(LifecycleState.pause);
        GlobalServices.nowPlayingService?.setVisible(false);
        PhoneDownloads.instance?.setForeground(false);
        unawaited(InboxBadge.instance.refresh());
        break;
      default:
        break;
    }
  }

  /// Whether a page, dialog or sheet is open that shouldn't close by itself. Settings, the
  /// player and dialogs are above the whole page; search and some sheets are above the tab.
  bool get _somethingOpen => _openBelowPlayer ?? (Navigator.of(context).canPop() || _tabDepth.keepsOpen);

  bool get _typing {
    final focused = FocusManager.instance.primaryFocus?.context;
    final field = focused?.findAncestorWidgetOfExactType<EditableText>();
    return field != null && !field.readOnly;
  }

  /// The first tab, or Downloads while the server can't be reached and it's in the bar.
  int get _landingTab {
    if (!ConnectivityService.instance.isOffline) return 0;
    final pages = Provider.of<SettingsBloc>(context, listen: false).currentSettings.bottomBarPages;
    return math.max(0, pages.indexOf('Downloads'));
  }

  /// Opens a tab at its first page, unless that's showing already.
  void _showTab(int index) {
    final pager = Provider.of<PagerBloc>(context, listen: false);
    if (pager.page.value == index && _tabNavigatorKey.currentState?.canPop() != true) return;
    pager.changePage(index);
  }

  /// Goes back to the first tab if the app was away for as long as the user chose.
  Future<void> _returnToFirstTab(DateTime? leftAt, DateTime resumedAt, Future<void> connectivity) async {
    // Left again while the links were checked.
    if (_leftAt != null) return;
    final settings = Provider.of<SettingsBloc>(context, listen: false).currentSettings;
    if (!shouldReturnToFirstTab(
      leftAt: leftAt,
      now: resumedAt,
      afterMinutes: settings.returnToFirstTabMinutes,
      somethingOpen: _somethingOpen,
      typing: _typing,
      openedFromOutside: _openedFromOutside,
    )) {
      return;
    }
    final tab = _landingTab;
    _showTab(tab);

    // Whether the server can be reached is still from before the app was left. Correct
    // the tab once that's known, but only for someone who hasn't touched anything yet.
    var touched = false;
    void onPointer(PointerEvent event) => touched = touched || event is PointerDownEvent;
    GestureBinding.instance.pointerRouter.addGlobalRoute(onPointer);
    try {
      await connectivity.timeout(const Duration(seconds: 5), onTimeout: () {});
    } finally {
      GestureBinding.instance.pointerRouter.removeGlobalRoute(onPointer);
    }
    if (!mounted || touched || _leftAt != null || _openedFromOutside || _somethingOpen || _typing) return;
    if (Provider.of<PagerBloc>(context, listen: false).page.value != tab) return;
    if (_tabNavigatorKey.currentState?.canPop() ?? false) return;
    _showTab(_landingTab);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    // Switching tabs drops whatever was pushed on top of the old one.
    _pageSub ??= Provider.of<PagerBloc>(context, listen: false).currentPage.listen((_) {
      _tabNavigatorKey.currentState?.popUntil((route) => route.isFirst);
    });
  }

  @override
  Widget build(BuildContext context) {
    final pager = Provider.of<PagerBloc>(context);
    final searchBloc = Provider.of<EpisodeBloc>(context);
    final backgroundColour = Theme.of(context).scaffoldBackgroundColor;

    return AnnotatedRegion<SystemUiOverlayStyle>(
      value: Theme.of(context).appBarTheme.systemOverlayStyle!,
      child: Scaffold(
        backgroundColor: backgroundColour,
        // Tab content and everything pushed from it live in a nested navigator
        // so the mini player and nav bar below stay mounted across pushes.
        body: NavigatorPopHandler<Object?>(
          onPopWithResult: (_) => _tabNavigatorKey.currentState?.maybePop(),
          child: HeroControllerScope(
            controller: _heroController,
            child: Navigator(
              key: _tabNavigatorKey,
              observers: [_tabDepth],
              onGenerateRoute: (settings) => MaterialPageRoute<void>(
                settings: settings,
                builder: (context) => CustomScrollView(
                  slivers: <Widget>[
                    SliverVisibility(
                      visible: widget.topBarVisible,
                      sliver: SliverAppBar(
                        title: ExcludeSemantics(child: TitleWidget()),
                        backgroundColor: Theme.of(context).scaffoldBackgroundColor,
                        floating: false,
                        pinned: true,
                        snap: false,
                        actions: <Widget>[
                          // Only takes space once another device is online.
                          const RemoteDevicesButton(hideWhenEmpty: true),
                          const TopBarShortcut(),
                          ValueListenableBuilder<ServerFeatures>(
                            valueListenable: ServerFeatures.current,
                            builder: (context, features, _) => !features.search
                                ? const SizedBox.shrink()
                                : IconButton(
                                tooltip: L.of(context)!.search_for_podcasts_hint,
                                icon: const Icon(PhosphorIconsRegular.magnifyingGlass),
                                onPressed: () async {
                                  await Navigator.push(
                                    context,
                                    defaultTargetPlatform == TargetPlatform.iOS
                                        ? MaterialPageRoute<void>(
                                            fullscreenDialog: false,
                                            settings: const RouteSettings(name: 'pinepods_search'),
                                            builder: (context) => const PinepodsSearch(),
                                          )
                                        : SlideRightRoute(
                                            widget: const PinepodsSearch(),
                                            settings: const RouteSettings(name: 'pinepods_search'),
                                          ),
                                  );
                                },
                              ),
                          ),
                          PopupMenuButton<String>(
                            onSelected: _menuSelect,
                            icon: const Icon(PhosphorIconsRegular.dotsThreeVertical),
                            itemBuilder: (BuildContext context) {
                              return <PopupMenuEntry<String>>[
                                if (feedbackUrl.isNotEmpty)
                                  PopupMenuItem<String>(
                                    textStyle: Theme.of(context).textTheme.titleMedium,
                                    value: 'feedback',
                                    child: Row(
                                      crossAxisAlignment: CrossAxisAlignment.center,
                                      children: [
                                        const Padding(
                                          padding: EdgeInsets.only(right: 8.0),
                                          child: Icon(PhosphorIconsRegular.chatCircleText, size: 18.0),
                                        ),
                                        Text(L.of(context)!.feedback_menu_item_label),
                                      ],
                                    ),
                                  ),
                                PopupMenuItem<String>(
                                  textStyle: Theme.of(context).textTheme.titleMedium,
                                  value: 'rss',
                                  child: Row(
                                    crossAxisAlignment: CrossAxisAlignment.center,
                                    children: [
                                      const Padding(
                                        padding: EdgeInsets.only(right: 8.0),
                                        child: Icon(PhosphorIconsRegular.rss, size: 18.0),
                                      ),
                                      Text(L.of(context)!.add_rss_feed_option),
                                    ],
                                  ),
                                ),
                                PopupMenuItem<String>(
                                  textStyle: Theme.of(context).textTheme.titleMedium,
                                  value: 'notes',
                                  child: Row(
                                    children: [
                                      const Padding(
                                        padding: EdgeInsets.only(right: 8.0),
                                        child: Icon(PhosphorIconsRegular.notePencil, size: 18.0),
                                      ),
                                      Text(L.of(context)!.listening_notes_title),
                                    ],
                                  ),
                                ),
                                if (AskService.instance.feature.value.ready)
                                  PopupMenuItem<String>(
                                    textStyle: Theme.of(context).textTheme.titleMedium,
                                    value: 'ask',
                                    child: Row(
                                      children: [
                                        const Padding(
                                          padding: EdgeInsets.only(right: 8.0),
                                          child: Icon(PhosphorIconsRegular.chatsCircle, size: 18.0),
                                        ),
                                        Text(L.of(context)!.ask_title),
                                      ],
                                    ),
                                  ),
                                PopupMenuItem<String>(
                                  textStyle: Theme.of(context).textTheme.titleMedium,
                                  value: 'settings',
                                  child: Row(
                                    children: [
                                      const Padding(
                                        padding: EdgeInsets.only(right: 8.0),
                                        child: Icon(PhosphorIconsFill.gear, size: 18.0),
                                      ),
                                      Text(L.of(context)!.settings_label),
                                    ],
                                  ),
                                ),
                              ];
                            },
                          ),
                        ],
                      ),
                    ),
                    StreamBuilder<int>(
                      stream: pager.currentPage,
                      builder: (BuildContext context, AsyncSnapshot<int> snapshot) {
                        return _fragment(snapshot.data, searchBloc);
                      },
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
        bottomNavigationBar: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            const DownloadStatusBar(),
            const MiniPlayer(),
            // Slides away under the mini player on pushed pages.
            ValueListenableBuilder<bool>(
              valueListenable: _tabDepth.atRoot,
              builder: (context, atRoot, child) {
                final bottomInset = MediaQuery.paddingOf(context).bottom;
                return TweenAnimationBuilder<double>(
                  tween: Tween(end: atRoot ? 1.0 : 0.0),
                  duration: const Duration(milliseconds: 280),
                  curve: Curves.easeOutCubic,
                  child: child,
                  builder: (context, t, child) => Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      ClipRect(
                        child: Align(alignment: Alignment.topCenter, heightFactor: t, child: child),
                      ),
                      SizedBox(height: bottomInset * (1 - t)),
                    ],
                  ),
                );
              },
              child: StreamBuilder<int>(
                stream: pager.currentPage,
                initialData: 0,
                builder: (BuildContext context, AsyncSnapshot<int> snapshot) {
                  final settingsBloc = Provider.of<SettingsBloc>(context);
                  return StreamBuilder<AppSettings>(
                    stream: settingsBloc.settings,
                    builder: (context, settingsSnapshot) => PinepodsBottomNav(
                      order: (settingsSnapshot.data ?? settingsBloc.currentSettings).bottomBarPages,
                      selectedIndex: snapshot.data ?? 0,
                      onSelect: pager.changePage,
                    ),
                  );
                },
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _fragment(int? index, EpisodeBloc searchBloc) {
    final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
    final pages = settingsBloc.currentSettings.bottomBarPages;
    return tabPage(pages[index != null && index >= 0 && index < pages.length ? index : 0]);
  }

  void _menuSelect(String choice) async {
    var textFieldController = TextEditingController();
    var podcastBloc = Provider.of<PodcastBloc>(context, listen: false);
    final theme = Theme.of(context);
    var url = '';

    switch (choice) {
      case 'notes':
        await Navigator.push(
          context,
          MaterialPageRoute<void>(
            settings: const RouteSettings(name: 'notes'),
            builder: (context) => const ListeningNotesPage(),
          ),
        );
        break;
      case 'ask':
        openAskPage(context);
        break;
      case 'settings':
        await Navigator.push(
          context,
          MaterialPageRoute<void>(
            fullscreenDialog: true,
            settings: const RouteSettings(name: 'settings'),
            builder: (context) => const Settings(),
          ),
        );
        break;
      case 'feedback':
        _launchFeedback();
        break;
      case 'rss':
        await showPlatformDialog<void>(
          context: context,
          useRootNavigator: false,
          builder: (_) => BasicDialogAlert(
            title: Text(L.of(context)!.add_rss_feed_option),
            content: Material(
              color: Colors.transparent,
              child: TextField(
                onChanged: (value) {
                  setState(() {
                    url = value;
                  });
                },
                controller: textFieldController,
                decoration: const InputDecoration(hintText: 'https://'),
              ),
            ),
            actions: <Widget>[
              BasicDialogAction(
                title: ActionText(L.of(context)!.cancel_button_label),
                onPressed: () {
                  Navigator.pop(context);
                },
              ),
              BasicDialogAction(
                title: ActionText(L.of(context)!.ok_button_label),
                iosIsDefaultAction: true,
                onPressed: () async {
                  Navigator.of(context).pop(); // Close the dialog first

                  // Show loading indicator
                  showDialog(
                    context: context,
                    barrierDismissible: false,
                    builder: (context) => const Center(child: CircularProgressIndicator()),
                  );

                  try {
                    await _handleRssUrl(url);
                  } catch (e) {
                    if (mounted) {
                      Navigator.of(context).pop(); // Close loading dialog
                      ScaffoldMessenger.of(context).showSnackBar(
                        SnackBar(content: Text(L.of(context)!.failed_to_load_podcast(e.toString())), backgroundColor: Colors.red),
                      );
                    }
                  }
                },
              ),
            ],
          ),
        );
        break;
    }
  }

  Future<void> _handleRssUrl(String url) async {
    try {
      // Get services
      final podcastApi = MobilePodcastApi();
      final pinepodsService = PinepodsService();

      // Load podcast feed from RSS
      final podcast = await podcastApi.loadFeed(url);

      // Create UnifiedPinepodsPodcast from the loaded feed
      final unifiedPodcast = UnifiedPinepodsPodcast(
        id: 0,
        indexId: 0,
        title: podcast.title ?? L.current.unknown_podcast,
        url: url,
        originalUrl: url,
        link: podcast.link ?? url,
        description: podcast.description ?? '',
        author: podcast.copyright ?? '',
        ownerName: podcast.copyright ?? '',
        image: podcast.image ?? '',
        artwork: podcast.image ?? '',
        lastUpdateTime: 0,
        categories: null,
        explicit: false,
        episodeCount: podcast.episodes?.length ?? 0,
      );

      // Check if podcast is already followed
      bool isFollowing = false;
      final settingsBloc = Provider.of<SettingsBloc>(context, listen: false);
      final settings = settingsBloc.currentSettings;
      final userId = settings.pinepodsUserId;

      if (userId != null) {
        try {
          isFollowing = await pinepodsService.checkPodcastExists(podcast.title ?? L.current.unknown_podcast, url, userId);
        } catch (e) {
          print('Failed to check if podcast exists: $e');
        }
      }

      if (mounted) {
        Navigator.of(context).pop(); // Close loading dialog

        // Navigate to podcast details page
        Navigator.push(
          context,
          MaterialPageRoute<void>(
            settings: const RouteSettings(name: 'pinepodspodcastdetails'),
            builder: (context) => PinepodsPodcastDetails(
              podcast: unifiedPodcast,
              isFollowing: isFollowing,
              onFollowChanged: (following) {
                // Handle follow state change if needed
              },
            ),
          ),
        );
      }
    } catch (e) {
      rethrow;
    }
  }

  void _launchFeedback() async {
    final uri = Uri.parse(feedbackUrl);

    if (!await launchUrl(uri, mode: LaunchMode.externalApplication)) {
      throw Exception('Could not launch $uri');
    }
  }

  void _launchEmail() async {
    final uri = Uri.parse('mailto:mobile-support@pinepods.online');

    if (await canLaunchUrl(uri)) {
      await launchUrl(uri);
    } else {
      throw 'Could not launch $uri';
    }
  }
}

/// Tracks whether the tab navigator is showing its root page. Dialogs and
/// sheets are ignored so they don't hide the nav bar.
class _TabDepthObserver extends NavigatorObserver {
  final ValueNotifier<bool> atRoot = ValueNotifier<bool>(true);
  int _pages = 0;
  final List<Route<dynamic>> _routes = [];

  /// Whether a dialog, a sheet or search is open on the tab.
  bool get keepsOpen =>
      _routes.any((route) => route is PopupRoute || const ['pinepods_search', 'search'].contains(route.settings.name));

  void _update(Route<dynamic> route, int delta) {
    if (route is! PageRoute) return;
    _pages += delta;
    // Post-frame: these callbacks fire during the navigator's build.
    WidgetsBinding.instance.addPostFrameCallback((_) => atRoot.value = _pages <= 1);
  }

  @override
  void didPush(Route<dynamic> route, Route<dynamic>? previousRoute) {
    _routes.add(route);
    _update(route, 1);
  }

  @override
  void didPop(Route<dynamic> route, Route<dynamic>? previousRoute) {
    _routes.remove(route);
    _update(route, -1);
  }

  @override
  void didRemove(Route<dynamic> route, Route<dynamic>? previousRoute) {
    _routes.remove(route);
    _update(route, -1);
  }

  @override
  void didReplace({Route<dynamic>? newRoute, Route<dynamic>? oldRoute}) {
    _routes.remove(oldRoute);
    if (newRoute != null) _routes.add(newRoute);
  }
}

class TitleWidget extends StatelessWidget {
  TitleWidget({super.key});

  String _generateGravatarUrl(String email, {int size = 40}) {
    final hash = md5.convert(utf8.encode(email.toLowerCase().trim())).toString();
    return 'https://www.gravatar.com/avatar/$hash?s=$size&d=identicon';
  }

  @override
  Widget build(BuildContext context) {
    return Consumer<SettingsBloc>(
      builder: (context, settingsBloc, child) {
        final settings = settingsBloc.currentSettings;
        final username = settings.pinepodsUsername;
        final email = settings.pinepodsUseGravatar ? settings.pinepodsEmail : null;

        if (username == null || username.isEmpty) {
          // Fallback to PinePods logo if no user is logged in - make it clickable
          return GestureDetector(
            onTap: () {
              Navigator.push(context, MaterialPageRoute(builder: (context) => const PinepodsUserStats()));
            },
            child: Padding(
              padding: const EdgeInsets.only(left: 2.0),
              child: Row(
                children: <Widget>[
                  const Text(
                    'Pine', // i18n-ignore
                    style: TextStyle(
                      color: Color(0xFF539e8a),
                      fontWeight: FontWeight.bold,
                      fontFamily: 'MontserratRegular',
                      fontSize: 18,
                    ),
                  ),
                  Text(
                    'Pods', // i18n-ignore
                    style: TextStyle(
                      color: Theme.of(context).brightness == Brightness.light ? Colors.black : Colors.white,
                      fontWeight: FontWeight.bold,
                      fontFamily: 'MontserratRegular',
                      fontSize: 18,
                    ),
                  ),
                ],
              ),
            ),
          );
        }

        return GestureDetector(
          onTap: () {
            Navigator.push(context, MaterialPageRoute(builder: (context) => const PinepodsUserStats()));
          },
          child: Padding(
            padding: const EdgeInsets.only(left: 2.0),
            child: Row(
              children: [
                // User Avatar
                CircleAvatar(
                  radius: 18,
                  backgroundColor: Colors.grey[300],
                  child: email != null && email.isNotEmpty
                      ? ClipOval(
                          child: Image.network(
                            _generateGravatarUrl(email),
                            width: 36,
                            height: 36,
                            fit: BoxFit.cover,
                            errorBuilder: (context, error, stackTrace) {
                              return Image.asset(
                                'assets/images/pinepods-logo.png',
                                width: 36,
                                height: 36,
                                fit: BoxFit.cover,
                              );
                            },
                          ),
                        )
                      : Image.asset('assets/images/pinepods-logo.png', width: 36, height: 36, fit: BoxFit.cover),
                ),
                const SizedBox(width: 12),
                // Username
                Flexible(
                  child: Text(
                    username,
                    style: TextStyle(
                      color: Theme.of(context).brightness == Brightness.light ? Colors.black : Colors.white,
                      fontWeight: FontWeight.w600,
                      fontSize: 16,
                    ),
                    overflow: TextOverflow.ellipsis,
                  ),
                ),
              ],
            ),
          ),
        );
      },
    );
  }
}
