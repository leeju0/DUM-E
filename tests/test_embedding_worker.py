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
