// Copyright 2020 Ben Hills and the project contributors. All rights reserved.
// Use of this source code is governed by a BSD-style license that can be
// found in the LICENSE file.

/// How long a timed sleep can fade the volume out before it pauses, in seconds.
const int minSleepFadeSeconds = 5;
const int maxSleepFadeSeconds = 30;
const int defaultSleepFadeSeconds = 8;

enum SleepType {
  none,
  time,
  episode,
  episodes,
  /// Stop when the current chapter ends.
  chapter,
}

final class Sleep {
  final SleepType type;
  final Duration duration;
  final int episodeCount;
  late DateTime endTime;

  Sleep({
    required this.type,
    this.duration = const Duration(milliseconds: 0),
    this.episodeCount = 0,
  }) {
    endTime = DateTime.now().add(duration);
  }

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is Sleep &&
          runtimeType == other.runtimeType &&
          type == other.type &&
          duration == other.duration &&
          episodeCount == other.episodeCount;

  @override
  int get hashCode => type.hashCode ^ duration.hashCode ^ episodeCount.hashCode;

  /// The same timer, starting now.
  Sleep again() => Sleep(type: type, duration: duration, episodeCount: episodeCount);

  Duration get timeRemaining => endTime.difference(DateTime.now());

  /// Stored form, e.g. "time:30" (minutes), "episodes:3", "episode", "chapter".
  String encode() => switch (type) {
        SleepType.none => '',
        SleepType.time => 'time:${duration.inMinutes}',
        SleepType.episodes => 'episodes:$episodeCount',
        SleepType.episode => 'episode',
        SleepType.chapter => 'chapter',
      };

  /// Reverses [encode]; null for an empty or unreadable value.
  static Sleep? decode(String value) {
    final parts = value.split(':');
    final n = parts.length > 1 ? int.tryParse(parts[1]) : null;
    switch (parts[0]) {
      case 'time':
        return n != null && n > 0 ? Sleep(type: SleepType.time, duration: Duration(minutes: n)) : null;
      case 'episodes':
        return n != null && n > 0 ? Sleep(type: SleepType.episodes, episodeCount: n) : null;
      case 'episode':
        return Sleep(type: SleepType.episode);
      case 'chapter':
        return Sleep(type: SleepType.chapter);
    }
    return null;
  }
}

/// How easily "shake to continue" takes a movement for a shake.
enum ShakeSensitivity {
  low,
  medium,
  high;

  static ShakeSensitivity decode(String? value) => values.asNameMap()[value] ?? medium;
}

/// The part of the day a kept sleep timer applies in, in minutes after
/// midnight. [from] after [to] wraps past midnight (e.g. 22:00-06:00).
final class SleepWindow {
  final int from;
  final int to;

  const SleepWindow(this.from, this.to);

  /// Stored as "from-to"; null for empty or unreadable (meaning any time).
  static SleepWindow? decode(String value) {
    final parts = value.split('-');
    if (parts.length != 2) return null;
    final from = int.tryParse(parts[0]);
    final to = int.tryParse(parts[1]);
    if (from == null || to == null || from == to) return null;
    return SleepWindow(from, to);
  }

  String encode() => '$from-$to';

  bool contains(DateTime time) {
    final minute = time.hour * 60 + time.minute;
    return from < to ? minute >= from && minute < to : minute >= from || minute < to;
  }
}
