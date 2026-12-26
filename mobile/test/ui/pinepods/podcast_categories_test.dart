import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/ui/pinepods/podcasts.dart';

void main() {
  test('categories are shown once, in order, without blanks', () {
    expect(
      visibleCategories({'10': 'Comedy', '2': ' News ', '3': 'news', '4': '  ', '1': 'Society & Culture'}),
      ['Society & Culture', 'News', 'Comedy'],
    );
    expect(visibleCategories(null), isEmpty);
  });
}
