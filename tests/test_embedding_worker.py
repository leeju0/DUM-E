import tempfile
import unittest
from pathlib import Path

from backend.chat_worker import EmbeddingWorker, WorkerError


class EmbeddingWorkerTest(unittest.TestCase):
    def test_rejects_a_folder_without_an_onnx_model(self):
        with tempfile.TemporaryDirectory() as folder:
            with self.assertRaisesRegex(WorkerError, "^INVALID_EMBEDDING_PATH$"):
                EmbeddingWorker().load(folder)

    def test_loads_the_onnx_session_from_an_installed_model_folder(self):
        from onnxruntime.datasets import get_example
        from shutil import copyfile

        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "onnx" / "model.onnx"
            path.parent.mkdir()
            copyfile(get_example("mul_1.onnx"), path)

            worker = EmbeddingWorker()
            self.assertEqual(worker.load(folder), str(path.resolve()))
            self.assertEqual(worker.session.get_providers(), ["CPUExecutionProvider"])

    def test_packs_contextual_token_bundles_into_consistent_3008_bit_chunks(self):
        import numpy as np
        from types import SimpleNamespace

        class Tokenizer:
            def encode(self, text, add_special_tokens=True):
                ids = [3] * len(text.split())
                return SimpleNamespace(ids=[0, *ids, 2] if add_special_tokens else ids)

        class Session:
            def run(self, outputs, inputs):
                ids = inputs["input_ids"]
                self.lengths.append(ids.shape[1])
                return [np.stack((ids, ids + 1), axis=-1).astype(np.float32)]

        session = Session()
        session.lengths = []
        worker = EmbeddingWorker()
        worker.session = session
        worker.tokenizer = Tokenizer()
        worker.input_types = {"input_ids": np.int64, "attention_mask": np.int64}
        worker.special_tokens = (0, 2)
        worker.projection = np.random.default_rng(0).standard_normal((2, 3008), dtype=np.float32)

        query = worker.embed_hd("기억을 찾아줘", is_query=True)
        self.assertEqual(len(bytes.fromhex(query)), 376)
        self.assertEqual(worker.embed_hd("기억을 찾아줘", is_query=True), query)
        indexed = worker.embed_hd("기억 " * 260, is_query=False)
        self.assertEqual(len(bytes.fromhex(indexed)), 2 * 376)
        self.assertEqual(session.lengths, [5, 5, 259, 39])
        name_query = worker.embed_hd("너의 창조자인 나의 이름은?", is_query=True)
        self.assertEqual(len(bytes.fromhex(name_query)), 2 * 376)
        self.assertEqual(len(bytes.fromhex(worker.embed_hd("내 이름은 예시에요.", is_query=True))), 376)
        self.assertEqual(len(bytes.fromhex(worker.embed_hd("내 이름이 뭐야?", is_query=False))), 376)
