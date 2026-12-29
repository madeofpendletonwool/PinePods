// How the phone's download queue is put into words, for the pages, the bar above the
// mini player and the notification alike.
import 'package:flutter/widgets.dart';
import 'package:pinepods_mobile/core/download_plan.dart';
import 'package:pinepods_mobile/l10n/L.dart';
import 'package:pinepods_mobile/l10n/app_localizations.dart';
import 'package:pinepods_mobile/services/download/phone_download_store.dart';
import 'package:pinepods_mobile/services/download/phone_downloads.dart';
import 'package:pinepods_mobile/ui/icons/phosphor_icons.dart';

String waitTitle(AppLocalizations l, WaitReason reason) => switch (reason) {
  WaitReason.turn => l.up_next_downloads,
  WaitReason.paused => l.downloads_paused,
  WaitReason.offline => l.downloads_waiting_connection,
  WaitReason.wifi => l.downloads_waiting_wifi,
  WaitReason.space => l.downloads_waiting_space,
  WaitReason.server => l.downloads_waiting_server,
  WaitReason.host => l.downloads_waiting_host,
  WaitReason.retry => l.downloads_waiting_retry,
};

IconData waitIcon(WaitReason reason) => switch (reason) {
  WaitReason.turn => PhosphorIconsRegular.clock,
  WaitReason.paused => PhosphorIconsRegular.pause,
  WaitReason.offline => PhosphorIconsRegular.wifiSlash,
  WaitReason.wifi => PhosphorIconsRegular.wifiHigh,
  WaitReason.space => PhosphorIconsRegular.hardDrives,
  WaitReason.server || WaitReason.host => PhosphorIconsRegular.cloudSlash,
  WaitReason.retry => PhosphorIconsRegular.arrowClockwise,
};

String problemText(AppLocalizations l, DownloadProblem? problem) => switch (problem) {
  DownloadProblem.gone => l.problem_gone,
  DownloadProblem.refused => l.problem_refused,
  DownloadProblem.hostError => l.problem_host_error,
  DownloadProblem.unreachable => l.problem_unreachable,
  DownloadProblem.unsupported => l.problem_unsupported,
  DownloadProblem.notAudio => l.problem_not_audio,
  DownloadProblem.unknown || null => l.problem_unknown,
};

String timeLeftText(AppLocalizations l, Duration left) {
  if (left.inMinutes < 1) return l.time_left_under_minute;
  final hours = left.inHours, minutes = left.inMinutes % 60;
  if (hours == 0) return l.time_left(l.minutes_count(minutes));
  if (hours >= 10 || minutes == 0) return l.time_left(l.hours_count(hours));
  return l.time_left(l.hours_minutes(l.hours_count(hours), l.minutes_count(minutes)));
}

/// "Downloading 12 of 40", or what is in the way.
String downloadsHeadline(AppLocalizations l, PhoneDownloads queue) {
  if (queue.pendingCount == 0) {
    final failed = queue.failed.length;
    return failed > 0 ? l.downloads_some_failed(failed) : l.downloads_all_done;
  }
  final hold = queue.hold;
  if (hold != null) return waitTitle(l, hold);
  return l.downloading_status((queue.doneCount + 1).clamp(1, queue.totalCount), queue.totalCount);
}

({String title, String text}) describeDownloads(PhoneDownloads queue) {
  final l = L.current;
  if (queue.pendingCount == 0) {
    final failed = queue.failed.length;
    return (
      title: queue.doneCount > 0 ? l.downloads_finished_text(queue.doneCount) : l.downloads_some_failed(failed),
      text: failed > 0 && queue.doneCount > 0 ? l.downloads_some_failed(failed) : '',
    );
  }
  final left = queue.timeLeft;
  return (
    title: downloadsHeadline(l, queue),
    text: [
      l.bytes_of(formatBytes(queue.receivedBytes), formatBytes(queue.totalBytes)),
      if (left != null) timeLeftText(l, left),
    ].join(' · '),
  );
}
