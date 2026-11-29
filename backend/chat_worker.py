import json
import os
from pathlib import Path
import sys
import traceback

MAX_NEW_TOKENS = 512
CONTEXT_BUDGET = 4096


class WorkerError(Exception):
    pass


class ChatWorker:
    def __init__(self):
        self.model = None
        self.tokenizer = None

    def load(self, path):
        try:
            directory = Path(path).expanduser()
            if not directory.is_absolute():
                raise ValueError("Expected an absolute path")
            directory = directory.resolve(strict=True)
            if not directory.is_dir() or not (directory / "config.json").is_file():
                raise ValueError("Expected an MLX model directory")
        except (OSError, RuntimeError, ValueError, TypeError) as error:
            raise WorkerError("INVALID_MODEL_PATH") from error
        try:
            from mlx_lm import generate, load
            from mlx_lm.sample_utils import make_sampler
        except ImportError as error:
            raise WorkerError("MLX_UNAVAILABLE") from error
        try:
            self.model, self.tokenizer = load(str(directory))
        except Exception as error:
            traceback.print_exc(file=sys.stderr)
            raise WorkerError("MODEL_LOAD_FAILED") from error
        self.generate = generate
        self.sampler = make_sampler(temp=0.3)
        return str(directory)

    def chat(self, messages, assistant_name):
        if self.model is None:
            raise WorkerError("MODEL_NOT_LOADED")
        if not isinstance(messages, list) or not messages or len(messages) % 2 != 1:
            raise WorkerError("INVALID_MESSAGES")
        for index, message in enumerate(messages):
            role = "user" if index % 2 == 0 else "assistant"
            if (
                not isinstance(message, dict)
                or message.get("role") != role
                or not isinstance(message.get("content"), str)
                or not message["content"].strip()
            ):
                raise WorkerError("INVALID_MESSAGES")

        system = {
            "role": "system",
            "content": (
                "You are a local AI assistant. Reply in the user's language. "
                f"Your display name is {json.dumps(assistant_name, ensure_ascii=False)}."
            ),
        }
        while True:
            tokens = self.tokenizer.apply_chat_template(
                [system, *messages],
                tokenize=True,
                return_dict=False,
                add_generation_prompt=True,
                enable_thinking=False,
            )
            if len(tokens) + MAX_NEW_TOKENS <= CONTEXT_BUDGET:
                break
            if len(messages) == 1:
                raise WorkerError("MESSAGE_TOO_LONG")
            messages = messages[2:]

        reply = self.generate(
            self.model, self.tokenizer, prompt=tokens, max_tokens=MAX_NEW_TOKENS,
            sampler=self.sampler, verbose=False,
        ).strip()
        if not reply:
            raise WorkerError("GENERATION_FAILED")
        return reply


class EmbeddingWorker:
    def __init__(self):
        self.session = None

    def load(self, path):
        try:
            model = Path(path).expanduser()
            if not model.is_absolute():
                raise ValueError("Expected an absolute path")
            if model.is_dir():
                nested = model / "onnx" / "model.onnx"
                model = nested if nested.is_file() else model / "model.onnx"
            if model.suffix.lower() != ".onnx" or not model.is_file():
                raise ValueError("Expected an ONNX model file")
            model = model.resolve(strict=True)
        except (OSError, RuntimeError, ValueError, TypeError) as error:
            raise WorkerError("INVALID_EMBEDDING_PATH") from error

        try:
            from onnxruntime import InferenceSession, disable_telemetry_events
        except ImportError as error:
            raise WorkerError("ONNX_RUNTIME_UNAVAILABLE") from error
        try:
            disable_telemetry_events()
            self.session = InferenceSession(str(model), providers=["CPUExecutionProvider"])
        except Exception as error:
            traceback.print_exc(file=sys.stderr)
            raise WorkerError("EMBEDDING_LOAD_FAILED") from error
        return str(model)


def run():
    # Preserve the JSON output channel even if a native library writes to stdout.
    with os.fdopen(os.dup(sys.stdout.fileno()), "w", encoding="utf-8") as protocol:
        os.dup2(sys.stderr.fileno(), sys.stdout.fileno())
        worker = EmbeddingWorker() if sys.argv[1:] == ["embedding"] else ChatWorker()
        for line in sys.stdin:
            try:
                request = json.loads(line)
                if not isinstance(request, dict):
                    raise WorkerError("INVALID_REQUEST")
                match request.get("command"):
                    case "load":
                        result = worker.load(request.get("path"))
                    case "chat" if isinstance(worker, ChatWorker):
                        result = worker.chat(request.get("messages"), request.get("assistantName"))
                    case _:
                        raise WorkerError("INVALID_REQUEST")
                response = {"result": result}
            except WorkerError as error:
                response = {"error": str(error)}
            except Exception:
                traceback.print_exc(file=sys.stderr)
                response = {"error": "GENERATION_FAILED"}
            print(json.dumps(response, ensure_ascii=False), file=protocol, flush=True)


if __name__ == "__main__":
    run()
