import asyncio
import gc
import json
import os
import tempfile
import threading
import time
from unittest import IsolatedAsyncioTestCase
from unittest.mock import MagicMock, patch

from fastapi import HTTPException

import main

MESSAGES = [main.ChatMessage(role="user", content="a private question")]


def chunk(text, finish=None):
    return {"choices": [{"delta": {"content": text}, "finish_reason": finish}]}


class ChatTests(IsolatedAsyncioTestCase):
    def setUp(self):
        self.llama = MagicMock()
        self.llama.create_chat_completion.return_value = [chunk('{"a"'), chunk(": 1}"), chunk("", "stop")]
        cache = main._ModelCache("llm", lambda _: self.llama)
        for patched in (
            patch.object(main, "_llama_models", cache),
            patch.object(main, "_resolve_gguf_path", lambda m: m),
        ):
            patched.start()
            self.addCleanup(patched.stop)

    def request(self, **extra):
        return main.ChatRequest(messages=MESSAGES, llm=main.LlmSpec(model="m.gguf"), **extra)

    async def run_chat(self, request):
        response = main.chat(request, x_ai_token=main.AUTH_TOKEN)
        return [json.loads(line) async for line in response.body_iterator]

    async def test_streams_progress_then_the_whole_reply(self):
        schema = {"type": "object"}
        events = await self.run_chat(self.request(json_schema=schema, max_tokens=50))
        self.assertEqual(events[-1], {"type": "result", "text": '{"a": 1}', "truncated": False})
        self.assertTrue(all(e["type"] == "progress" for e in events[:-1]))
        options = self.llama.create_chat_completion.call_args.kwargs
        self.assertEqual(options["response_format"], {"type": "json_object", "schema": schema})
        self.assertEqual(options["max_tokens"], 50)
        self.assertFalse(main._llm_lock.locked())

    async def test_failures_name_no_text_from_the_prompt(self):
        self.llama.create_chat_completion.side_effect = RuntimeError("bad: a private question")
        with self.assertLogs("pinepods-ai", level="ERROR") as logs:
            events = await self.run_chat(self.request())
        self.assertEqual(events[-1], {"type": "error", "error": "chat failed: RuntimeError"})
        self.assertNotIn("private", " ".join(logs.output))
        self.assertFalse(main._llm_lock.locked())

    async def test_a_prompt_over_the_context_window_says_so(self):
        self.llama.create_chat_completion.side_effect = ValueError("Requested tokens (9) exceed context window of 8")
        with self.assertLogs("pinepods-ai", level="ERROR"):
            events = await self.run_chat(self.request())
        self.assertEqual(events[-1]["error"], "prompt too long")

    async def test_waits_for_other_llm_jobs(self):
        main._llm_lock.acquire()
        timer = threading.Timer(2.5, main._llm_lock.release)
        timer.start()
        events = await self.run_chat(self.request())
        self.assertEqual(events[0].get("status"), "queued")
        self.assertEqual(events[-1]["type"], "result")

    async def test_a_caller_that_hangs_up_frees_the_model(self):
        def endless():
            while True:
                time.sleep(0.01)
                yield chunk("word ")

        self.llama.create_chat_completion.side_effect = lambda **_: endless()
        response = main.chat(self.request(), x_ai_token=main.AUTH_TOKEN)
        writing = asyncio.Event()

        async def receive():
            await writing.wait()
            return {"type": "http.disconnect"}

        async def send(message):
            if b"writing" in message.get("body", b""):
                writing.set()

        gc.disable()
        self.addCleanup(gc.enable)
        await asyncio.wait_for(response({"type": "http", "asgi": {"spec_version": "2.0"}}, receive, send), 10)
        self.assertFalse(main._llm_lock.locked())

    async def test_ad_detection_lets_a_chat_in_between_windows(self):
        order = []

        def window(*_):
            order.append("ads")
            time.sleep(0.3)
            return []

        self.llama.create_chat_completion.side_effect = lambda **_: order.append("chat") or [chunk("hi", "stop")]
        words = [main.Segment(start=i, end=i + 1, text="word " * 200) for i in range(24)]
        with patch.object(main, "_detect_window", window):
            detection = main.detect_ads(main.DetectAdsRequest(segments=words, llm=main.LlmSpec(model="m.gguf")), x_ai_token=main.AUTH_TOKEN)

            async def detect():
                return [json.loads(line) async for line in detection.body_iterator]

            running = asyncio.create_task(detect())
            await asyncio.sleep(0.1)
            await self.run_chat(self.request())
            events = await running
        self.assertGreater(order.count("ads"), 5)
        self.assertLess(order.index("chat"), len(order) - 1, order)
        progress = [e["progress"] for e in events if e["type"] == "progress"]
        self.assertEqual(progress, sorted(progress))
        self.assertFalse(main._llm_lock.locked())

    async def test_only_local_models_run_here(self):
        for spec in (main.LlmSpec(backend="remote", model="x", url="http://llm/v1"), main.LlmSpec(model=None)):
            with patch.object(main, "LLM_MODEL_DEFAULT", ""), self.assertRaises(HTTPException) as refused:
                main.chat(main.ChatRequest(messages=MESSAGES, llm=spec), x_ai_token=main.AUTH_TOKEN)
            self.assertEqual(refused.exception.status_code, 400)

    async def test_health_says_what_chat_can_use(self):
        with patch.object(main, "_list_local_ggufs", lambda: ["m.gguf"]):
            health = await main.health()
        self.assertIn("chat", health["features"])
        self.assertEqual(health["llm_local"], ["m.gguf"])
        self.assertEqual(health["llm_n_ctx"], main.LLM_N_CTX)


class SetupTests(IsolatedAsyncioTestCase):
    def test_models_in_subfolders_are_found_by_name(self):
        with tempfile.TemporaryDirectory() as folder:
            folder = os.path.realpath(folder)
            path = os.path.join(folder, "qwen", "m.gguf")
            os.makedirs(os.path.dirname(path))
            open(path, "w").close()
            with patch.object(main, "MODELS_DIR", folder):
                self.assertEqual(main._list_local_ggufs(), ["m.gguf"])
                self.assertEqual(main._resolve_gguf_path("m.gguf"), path)
                with self.assertRaises(HTTPException):
                    main._resolve_gguf_path("other.gguf")

    async def test_chat_is_offered_only_with_the_right_token(self):
        with patch.object(main, "AUTH_TOKEN", "secret"):
            self.assertEqual((await main.health("wrong"))["features"], [])
            self.assertEqual((await main.health(None))["features"], [])
            self.assertEqual((await main.health("secret"))["features"], ["chat", "embed"])
        with patch.object(main, "AUTH_TOKEN", ""):
            self.assertEqual((await main.health(None))["features"], ["chat", "embed"])
