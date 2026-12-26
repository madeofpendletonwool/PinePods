import 'package:flutter_test/flutter_test.dart';
import 'package:pinepods_mobile/core/media_type.dart';
import 'package:pinepods_mobile/entities/episode.dart';

const _stream = 'https://pods.example.com/api/data/stream/5?api_key=k&user_id=1';

Episode _episode({String contentUrl = _stream, String? link, bool isVideo = false}) =>
    Episode(guid: 'g', podcast: 'p', contentUrl: contentUrl, link: link, isVideo: isVideo);

void main() {
  group('serverStreamType', () {
    String? type(String link, {bool isVideo = false}) => serverStreamType(_episode(link: link, isVideo: isVideo));

    test('goes by the original address', () {
      expect(type('https://cdn.example.com/ep.mp4'), 'video/mp4');
      expect(type('https://cdn.example.com/EP.M4V?x=1'), 'video/mp4');
      expect(type('https://cdn.example.com/ep.mov'), 'video/quicktime');
      expect(type('https://cdn.example.com/ep.m4a'), 'audio/mp4');
      expect(type('https://track.example.com/redirect.mp3/cdn.example.com/ep.mp4'), 'video/mp4');
    });

    test('leaves MP3s and unknown files to the server', () {
      expect(type('https://cdn.example.com/ep.mp3'), isNull);
      expect(type('https://cdn.example.com/ep.mp3', isVideo: true), isNull);
      expect(type('https://cdn.example.com/play?id=4'), isNull);
      expect(serverStreamType(_episode()), isNull);
    });

    test('believes the server that a file is video', () {
      expect(type('https://cdn.example.com/play?id=4', isVideo: true), 'video/mp4');
    });

    test('is only for the server, and not for YouTube', () {
      expect(serverStreamType(_episode(contentUrl: 'https://cdn.example.com/ep.mp4', link: 'https://cdn.example.com/ep.mp4')), isNull);
      expect(serverStreamType(_episode(contentUrl: '$_stream&type=youtube', link: 'https://a/ep.mp4', isVideo: true)), isNull);
    });
  });

  test('streamTypeAt goes by the address in the feed', () {
    expect(streamTypeAt(_stream, feedUrl: 'https://a/ep.m4a', isVideo: false), 'audio/mp4');
    expect(streamTypeAt('https://a/ep.m4a', feedUrl: 'https://a/ep.m4a', isVideo: false), isNull);
  });

  test('downloads keep an extension the players accept', () {
    String? extension(String url, {bool isVideo = false}) => downloadExtension(_episode(contentUrl: url, isVideo: isVideo));
    expect(extension('https://a/ep.mp3'), '.mp3');
    expect(extension('https://a/ep.MP3?token=1'), '.mp3');
    expect(extension('https://a/ep.m4a'), '.m4a');
    expect(extension('https://a/ep.mp4'), '.mp4');
    expect(extension('https://a/track/b/ep.m4v'), '.m4v');
    expect(extension('https://a/play?id=4'), isNull);
    expect(extension('https://a/play?id=4', isVideo: true), '.mp4');
  });
}
