import json
import os
import tempfile
from contextlib import contextmanager
from unittest import IsolatedAsyncioTestCase, TestCase
from unittest.mock import Mock, patch

from fastapi import HTTPException

import main


def request(**llm):
    return main.DetectAdsRequest(
        segments=[main.Segment(start=10, end=40, text="A word from our sponsor.")],
        llm=main.LlmSpec(**llm),
    )


class AdDetectionTests(IsolatedAsyncioTestCase):
    async def test_the_local_model_finds_ads(self):
        model = Mock()
        model.create_chat_completion.return_value = {
            "choices": [{"message": {"content": 'Sure! {"ads":[{"start_index":0,"end_index":0}]} Done.'}}],
        }

        @contextmanager
        def use(_):
            yield model

        with patch.object(main._llama_models, "use", use):
            response = main.detect_ads(request(model="m.gguf"), x_ai_token=main.AUTH_TOKEN)
            events = [json.loads(chunk) async for chunk in response.body_iterator]
        self.assertEqual(events[-1], {"type": "result", "segments": [{"start": 10.0, "end": 40.0}]})
        self.assertFalse(main._llm_lock.locked())

    async def test_never_calls_a_remote_address(self):
        for backend in ("remote", "anthropic"):
            with patch.object(main.requests, "post") as post, self.assertRaises(HTTPException) as refused:
                main.detect_ads(request(backend=backend, url="http://internal/v1"), x_ai_token=main.AUTH_TOKEN)
            self.assertEqual(refused.exception.status_code, 400)
            post.assert_not_called()


class ReplyTests(TestCase):
    def test_finds_the_json_in_a_reply(self):
        self.assertEqual(main._extract_json('Here: {"ads": []} ok'), {"ads": []})
        self.assertEqual(main._extract_json("ads: [1, 2]."), [1, 2])
        for junk in ("nothing", "} {", "{broken}", "{" * 200_000):
            self.assertIsNone(main._extract_json(junk))


class PathTests(TestCase):
    def test_files_outside_the_allowed_folders_are_refused(self):
        with tempfile.TemporaryDirectory() as top:
            top = os.path.realpath(top)
            media, outside = os.path.join(top, "media"), os.path.join(top, "media-secret")
            for folder in (media, outside):
                os.mkdir(folder)
                open(os.path.join(folder, "a.mp3"), "w").close()
            os.symlink(os.path.join(outside, "a.mp3"), os.path.join(media, "link.mp3"))
            with patch.object(main, "ALLOWED_BASE", media):
                self.assertEqual(main._resolve_media_path(f"{media}/a.mp3"), f"{media}/a.mp3")
                for path in (f"{outside}/a.mp3", f"{media}/../media-secret/a.mp3", f"{media}/link.mp3", media):
                    with self.assertRaises(HTTPException) as refused:
                        main._resolve_media_path(path)
                    self.assertEqual(refused.exception.status_code, 400, path)


class WaitingTests(TestCase):
    """The card shows a job as waiting until a line without the `queued` status comes."""

    def statuses(self, lines):
        return [json.loads(line).get("status") for line in lines]

    def test_a_detection_that_waited_says_when_it_runs(self):
        running = []
        with patch.object(main, "_llm_lock") as lock, patch.object(main, "_detect_window", lambda *a: running.append(1) or []):
            lock.acquire.side_effect = [False, True]
            request = main.DetectAdsRequest(segments=[], llm=main.LlmSpec(model="m.gguf"))
            stream = main._detect(request, [{"start": 0.0, "end": 5.0, "text": "hello"}])
            self.assertEqual(self.statuses([next(stream), next(stream)]), ["queued", None])
            self.assertEqual(running, [], "said before the first window is done")
            stream.close()
            lock.release.assert_called_once()

    def test_a_transcription_that_waited_says_when_it_runs(self):
        with patch.object(main, "_transcribe_slots") as slots, patch.object(main, "_resolve_media_path", lambda p: p), \
                patch.object(main, "_JobStream", lambda stream: stream), patch.object(main, "_whisper_models") as models:
            slots.acquire.side_effect = [False, True]
            stream = main.transcribe(main.TranscribeRequest(file_path="a.mp3"), x_ai_token=main.AUTH_TOKEN)
            self.assertEqual(self.statuses([next(stream), next(stream)]), ["queued", None])
            models.use.assert_not_called()
            stream.close()
            slots.release.assert_called_once()
