import json
from unittest import IsolatedAsyncioTestCase
from unittest.mock import Mock, patch

import main


class RemoteAdDetectionTests(IsolatedAsyncioTestCase):
    async def detect_with_provider(self, model, base_url, endpoint):
        request = main.DetectAdsRequest(
            segments=[main.Segment(start=10, end=40, text="A word from our sponsor.")],
            llm=main.LlmSpec(backend="remote", model=model, url=base_url),
        )
        reply = Mock(status_code=200)
        reply.json.return_value = {
            "choices": [{"message": {"content": '{"ads":[{"start_index":0,"end_index":0}]}'}}],
        }
        with patch.object(main.requests, "post", return_value=reply) as post:
            response = main.detect_ads(request, x_ai_token=main.AUTH_TOKEN)
            events = [json.loads(chunk) async for chunk in response.body_iterator]

        self.assertEqual(events[-1], {"type": "result", "segments": [{"start": 10.0, "end": 40.0}]})
        self.assertEqual(post.call_args.args[0], endpoint)
        return post.call_args.kwargs["json"]

    async def test_openai_uses_max_completion_tokens_without_temperature(self):
        endpoint = "https://api.openai.com/v1/chat/completions"
        urls = (
            ("https://api.openai.com/v1/", endpoint),
            (endpoint, endpoint),
            ("https://API.OPENAI.COM:443/v1", "https://API.OPENAI.COM:443/v1/chat/completions"),
        )
        for base_url, resolved_url in urls:
            with self.subTest(url=base_url):
                payload = await self.detect_with_provider("gpt-6-luna", base_url, resolved_url)
                self.assertEqual(payload.get("max_completion_tokens"), main.LLM_MAX_TOKENS)
                self.assertNotIn("max_tokens", payload)
                self.assertNotIn("temperature", payload)

    async def test_other_openai_compatible_endpoints_keep_legacy_options(self):
        payload = await self.detect_with_provider(
            "llama3.2", "http://ollama:11434/v1", "http://ollama:11434/v1/chat/completions"
        )
        self.assertEqual(payload.get("max_tokens"), main.LLM_MAX_TOKENS)
        self.assertEqual(payload.get("temperature"), 0.1)
        self.assertNotIn("max_completion_tokens", payload)
