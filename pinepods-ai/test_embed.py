import base64
import os
import struct
import tempfile
import threading
import types
from unittest import TestCase
from unittest.mock import MagicMock, patch

import numpy as np
from fastapi import HTTPException

import main


class FakeModel:
    """Counts what it's given: the vector of a text is its length and the number of padding tokens it
    was wrongly shown."""

    def __init__(self):
        self.batches = []

    def get_inputs(self):
        return [types.SimpleNamespace(name=n) for n in ("input_ids", "attention_mask")]

    def run(self, _, inputs):
        ids, mask = inputs["input_ids"], inputs["attention_mask"]
        self.batches.append(ids.shape)
        hidden = np.zeros((*ids.shape, 2), np.float32)
        hidden[..., 0] = ids
        hidden[..., 1] = np.where(mask == 0, 1000, 1)
        return [hidden]


def tokenizer(texts):
    return [types.SimpleNamespace(ids=[len(t)] * len(t.split())) for t in texts]


def floats(vector):
    raw = base64.b64decode(vector)
    return struct.unpack(f"<{len(raw) // 4}f", raw)


class EmbedTests(TestCase):
    def setUp(self):
        self.model, self.seen = FakeModel(), []

        def encode_batch(texts):
            self.seen.extend(texts)
            return tokenizer(texts)

        loaded = (self.model, types.SimpleNamespace(encode_batch=encode_batch))
        for patched in (
            patch.object(main, "_embed_models", main._ModelCache("embedding", lambda _: loaded)),
            patch.object(main, "_embed_installed", lambda: True),
        ):
            patched.start()
            self.addCleanup(patched.stop)

    def embed(self, texts, kind="passage"):
        return main.embed(main.EmbedRequest(texts=texts, kind=kind), x_ai_token=main.AUTH_TOKEN)

    def test_vectors_come_back_in_order_with_length_one(self):
        texts = ["one two three four five", "one", "one two"] * 5
        reply = self.embed(texts)
        self.assertEqual(reply["model"], main.EMBED_MODEL)
        vectors = [floats(v) for v in reply["vectors"]]
        self.assertEqual(len(vectors), len(texts))
        for text, (a, b) in zip(texts, vectors):
            self.assertAlmostEqual(a * a + b * b, 1, places=5)
            # Padding would have changed it.
            self.assertAlmostEqual(a / b, len("passage: " + text), places=2)
        self.assertTrue(all(rows <= main.EMBED_BATCH for rows, _ in self.model.batches))

    def test_the_model_is_told_what_a_text_is(self):
        self.embed(["who?"], "query")
        self.embed(["me"])
        self.assertEqual(self.seen, ["query: who?", "passage: me"])

    def test_questions_dont_wait_for_a_download(self):
        with patch.object(main, "_embed_installed", lambda: False):
            with self.assertRaises(HTTPException) as refused:
                self.embed(["who?"], "query")
            self.assertEqual(refused.exception.status_code, 503)
            self.assertEqual(len(self.embed(["me"])["vectors"]), 1)

    def test_other_jobs_dont_hold_it_up(self):
        main._llm_lock.acquire()
        self.addCleanup(main._llm_lock.release)
        done = threading.Event()
        threading.Thread(target=lambda: (self.embed(["me"]), done.set()), daemon=True).start()
        self.assertTrue(done.wait(5))

    def test_failures_name_no_text(self):
        self.model.run = MagicMock(side_effect=RuntimeError("bad: a private passage"))
        with self.assertLogs("pinepods-ai", level="ERROR") as logs, self.assertRaises(HTTPException) as failed:
            self.embed(["a private passage"])
        self.assertNotIn("private", failed.exception.detail + " ".join(logs.output))
        self.assertFalse(main._embed_lock.locked())

    def test_it_takes_a_limited_number_of_texts(self):
        for texts in ([], ["x"] * (main.EMBED_MAX_TEXTS + 1)):
            with self.assertRaises(HTTPException) as refused:
                self.embed(texts)
            self.assertEqual(refused.exception.status_code, 400)


class InstalledTests(TestCase):
    def test_every_file_is_needed(self):
        with tempfile.TemporaryDirectory() as folder, patch.object(main, "MODELS_DIR", folder):
            for name in main.EMBED_FILES:
                self.assertFalse(main._embed_installed())
                path = os.path.join(main._embed_dir(), name)
                os.makedirs(os.path.dirname(path), exist_ok=True)
                open(path, "w").close()
            self.assertTrue(main._embed_installed())
