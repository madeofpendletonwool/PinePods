/// The choices for how many minutes away bring the app back to its first tab (0 = never).
const List<int> returnToFirstTabChoices = [0, 30, 60, 240];

/// Whether an app that comes back to the front should go to its first tab.
///
/// [leftAt] is when the app was left, null if it wasn't. Someone in the middle of
/// something, or who opened the app through a link, stays where they are.
bool shouldReturnToFirstTab({
  required DateTime? leftAt,
  required DateTime now,
  required int afterMinutes,
  bool somethingOpen = false,
  bool typing = false,
  bool openedFromOutside = false,
}) {
  if (afterMinutes <= 0 || leftAt == null) return false;
  if (somethingOpen || typing || openedFromOutside) return false;
  // Negative when the clock was put back, so that never counts as time away.
  return now.difference(leftAt) >= Duration(minutes: afterMinutes);
}
