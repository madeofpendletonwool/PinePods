import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/core/tab_return.dart';

void main() {
  final left = DateTime(2026, 5, 1, 12);

  bool returns(
    Duration away, {
    int after = 30,
    bool somethingOpen = false,
    bool typing = false,
    bool openedFromOutside = false,
  }) =>
      shouldReturnToFirstTab(
        leftAt: left,
        now: left.add(away),
        afterMinutes: after,
        somethingOpen: somethingOpen,
        typing: typing,
        openedFromOutside: openedFromOutside,
      );

  test('goes once the chosen time has passed', () {
    expect(returns(const Duration(minutes: 29, seconds: 59)), isFalse);
    expect(returns(const Duration(minutes: 30)), isTrue);
    expect(returns(const Duration(hours: 3), after: 240), isFalse);
    expect(returns(const Duration(days: 2), after: 240), isTrue);
  });

  test('never goes when it is off, or when the app was not left', () {
    expect(returnToFirstTabChoices.first, 0);
    expect(returns(const Duration(days: 2), after: 0), isFalse);
    expect(shouldReturnToFirstTab(leftAt: null, now: left, afterMinutes: 30), isFalse);
  });

  test('a clock that was put back is not time away', () {
    expect(returns(const Duration(hours: -5)), isFalse);
  });

  test('stays with whatever the user is in the middle of', () {
    const away = Duration(hours: 5);
    expect(returns(away, somethingOpen: true), isFalse);
    expect(returns(away, typing: true), isFalse);
    expect(returns(away, openedFromOutside: true), isFalse);
  });
}
