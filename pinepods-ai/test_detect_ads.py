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
