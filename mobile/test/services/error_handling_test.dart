import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/services/error_handling_service.dart';

void main() {
  // A server on a LAN address that can't be reached doesn't refuse, it times out.
  test('a timeout is a connection error, also once it is part of a message', () {
    final timeout = TimeoutException('Future not completed', const Duration(seconds: 15));
    expect(ErrorHandlingService.isServerConnectionError(timeout), isTrue);
    expect(ErrorHandlingService.isServerConnectionError('Failed to load server downloads: $timeout'), isTrue);
    expect(ErrorHandlingService.isServerConnectionError('Failed to load: 404'), isFalse);
  });
}
