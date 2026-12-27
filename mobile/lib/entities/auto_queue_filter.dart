/// Which new episodes of a podcast the server leaves out of the queue. Nulls and no phrases mean
/// no limit.
class AutoQueueFilter {
  /// An episode with any of these in its title is left out (any case).
  final List<String> skipPhrases;
  final int? minMinutes;
  final int? maxMinutes;

  const AutoQueueFilter({this.skipPhrases = const [], this.minMinutes, this.maxMinutes});

  factory AutoQueueFilter.fromJson(Map<String, dynamic> json) => AutoQueueFilter(
        skipPhrases: (json['skip_phrases'] as List<dynamic>? ?? const []).whereType<String>().toList(),
        minMinutes: (json['min_minutes'] as num?)?.toInt(),
        maxMinutes: (json['max_minutes'] as num?)?.toInt(),
      );

  Map<String, dynamic> toJson() => {
        'skip_phrases': skipPhrases,
        'min_minutes': minMinutes,
        'max_minutes': maxMinutes,
      };

  bool get isEmpty => skipPhrases.isEmpty && minMinutes == null && maxMinutes == null;
}
