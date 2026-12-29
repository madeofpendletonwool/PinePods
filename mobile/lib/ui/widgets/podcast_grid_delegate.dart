import 'package:flutter/widgets.dart';

/// The layout setting for the grid between the compact (1) and the large one (2).
/// It came later, so it follows them in number.
const int mediumGridLayout = 3;

/// Podcast covers for a grid layout setting: five, four or three to a row on a
/// phone, and as many of about that size as fit on anything wider.
SliverGridDelegate podcastGridDelegate(BuildContext context, int layout) {
  const spacing = 10.0;
  if (MediaQuery.sizeOf(context).width < 600) {
    return SliverGridDelegateWithFixedCrossAxisCount(
      crossAxisCount: switch (layout) { 1 => 5, mediumGridLayout => 4, _ => 3 },
      mainAxisSpacing: spacing,
      crossAxisSpacing: spacing,
    );
  }
  return SliverGridDelegateWithMaxCrossAxisExtent(
    maxCrossAxisExtent: switch (layout) { 1 => 100, mediumGridLayout => 130, _ => 160 },
    mainAxisSpacing: spacing,
    crossAxisSpacing: spacing,
  );
}
