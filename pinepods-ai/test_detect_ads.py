import json
from unittest import IsolatedAsyncioTestCase
from unittest.mock import Mock, patch

import main


AD_RESULT = {"type": "result", "segments": [{"start": 10.0, "end": 40.0}]}
OPENAI_ENDPOINT = "https://api.openai.com/v1/chat/completions"
OLLAMA_ENDPOINT = "http://ollama:11434/v1/chat/completions"


def ad_reply():
    reply = Mock(status_code=200)
    reply.json.return_value = {
        "choices": [{"message": {"content": '{"ads":[{"start_index":0,"end_index":0}]}'}}],
    }
    return reply


def bad_request(param, code):
    reply = Mock(status_code=400)
    reply.json.return_value = {"error": {"param": param, "code": code}}
    reply.raise_for_status.side_effect = main.requests.HTTPError("400 Bad Request", response=reply)
    return reply


class RemoteAdDetectionTests(IsolatedAsyncioTestCase):
    async def detect_with_provider(self, model, base_url, endpoint, *replies):
        request = main.DetectAdsRequest(
            segments=[main.Segment(start=10, end=40, text="A word from our sponsor.")],
            llm=main.LlmSpec(backend="remote", model=model, url=base_url),
        )
        with patch.object(main.requests, "post", side_effect=replies or (ad_reply(),)) as post:
            response = main.detect_ads(request, x_ai_token=main.AUTH_TOKEN)
            events = [json.loads(chunk) async for chunk in response.body_iterator]

        self.assertTrue(post.called)
        for call in post.call_args_list:
            self.assertEqual(call.args[0], endpoint)
        return events[-1], [call.kwargs["json"] for call in post.call_args_list]

    async def test_openai_uses_max_completion_tokens_and_keeps_supported_temperature(self):
        urls = (
            ("https://api.openai.com/v1/", OPENAI_ENDPOINT),
            (OPENAI_ENDPOINT, OPENAI_ENDPOINT),
            ("https://API.OPENAI.COM:443/v1", "https://API.OPENAI.COM:443/v1/chat/completions"),
        )
        for base_url, resolved_url in urls:
            with self.subTest(url=base_url):
                result, (payload,) = await self.detect_with_provider("gpt-4.1-mini", base_url, resolved_url)
                self.assertEqual(result, AD_RESULT)
                self.assertEqual(payload.get("max_completion_tokens"), main.LLM_MAX_TOKENS)
                self.assertNotIn("max_tokens", payload)
                self.assertEqual(payload.get("temperature"), 0.1)

    async def test_openai_retries_once_without_rejected_temperature(self):
        result, calls = await self.detect_with_provider(
            "gpt-6-luna",
            OPENAI_ENDPOINT,
            OPENAI_ENDPOINT,
            bad_request("temperature", "unsupported_value"),
            ad_reply(),
        )
        self.assertEqual(result, AD_RESULT)
        first, retry = calls
        self.assertEqual(first.get("temperature"), 0.1)
        self.assertEqual(first.get("max_completion_tokens"), main.LLM_MAX_TOKENS)
        self.assertNotIn("temperature", retry)
        self.assertEqual(retry, {key: value for key, value in first.items() if key != "temperature"})

    async def test_only_openai_temperature_errors_get_this_retry(self):
        cases = (
            ("gpt-6-luna", OPENAI_ENDPOINT, "reasoning_effort"),
            ("llama3.2", OLLAMA_ENDPOINT, "temperature"),
        )
        for model, endpoint, param in cases:
            with self.subTest(model=model), self.assertLogs("pinepods-ai", level="ERROR"):
                result, calls = await self.detect_with_provider(
                    model, endpoint, endpoint, bad_request(param, "unsupported_parameter"), ad_reply()
                )
                self.assertEqual(result["type"], "error")
                self.assertEqual(len(calls), 1)

    async def test_other_openai_compatible_endpoints_keep_legacy_options(self):
        result, (payload,) = await self.detect_with_provider(
            "llama3.2", "http://ollama:11434/v1", OLLAMA_ENDPOINT
        )
        self.assertEqual(result, AD_RESULT)
        self.assertEqual(payload.get("max_tokens"), main.LLM_MAX_TOKENS)
        self.assertEqual(payload.get("temperature"), 0.1)
        self.assertNotIn("max_completion_tokens", payload)
