import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import type { ModelKind } from "./settings";

export type Message = { role: "user" | "assistant"; content: string };
export type DownloadProgress = { percent: number; remainingSeconds: number | null };

export const defaultModels = {
  chat: {
    name: "Gemma 4 E2B IT MLX 4-bit",
    url: "https://huggingface.co/mlx-community/gemma-4-e2b-it-4bit",
    details: "약 3.58 GB",
  },
  embedding: {
    name: "multilingual-e5-small",
    url: "https://huggingface.co/intfloat/multilingual-e5-small",
    details: "FP32 ONNX · 약 492 MB",
  },
};

export const desktopAvailable = isTauri();

export function getLoadedModel(kind: ModelKind): Promise<string | null> {
  return invoke("model_status", { kind });
}

export function loadModel(kind: ModelKind, path: string): Promise<string> {
  return invoke("load_model", { kind, path });
}

export function unloadModel(kind: ModelKind): Promise<void> {
  return invoke("unload_model", { kind });
}

export type ModelBatchResults<T> = Record<ModelKind, PromiseSettledResult<T>>;

export async function loadAllModels(paths: Record<ModelKind, string>): Promise<ModelBatchResults<string>> {
  const [chat, embedding] = await Promise.allSettled([
    loadModel("chat", paths.chat),
    loadModel("embedding", paths.embedding),
  ]);
  return { chat, embedding };
}

export async function unloadAllModels(): Promise<ModelBatchResults<void>> {
  const [chat, embedding] = await Promise.allSettled([
    unloadModel("chat"),
    unloadModel("embedding"),
  ]);
  return { chat, embedding };
}

export function generateReply(chatId: string | null, userInput: string, assistantName: string, onDelta: (text: string) => void): Promise<string> {
  const chunks = new Channel<string>(onDelta);
  return invoke<string>("send_message", { chatId, userInput, assistantName, chunks }).finally(() => {
    chunks.onmessage = () => {};
  });
}

export function installModel(kind: ModelKind, replaceExisting: boolean, onProgress: (update: DownloadProgress) => void): Promise<string> {
  const progress = new Channel<DownloadProgress>();
  progress.onmessage = onProgress;
  return invoke("install_model", { kind, replaceExisting, progress });
}

export function cancelModelInstall(): Promise<void> {
  return invoke("cancel_model_install");
}

export function defaultModelInstalled(kind: ModelKind): Promise<boolean> {
  return invoke("default_model_installed", { kind });
}

export function removeDefaultModel(kind: ModelKind): Promise<string | null> {
  return invoke("remove_default_model", { kind });
}

export function openModelPage(kind: ModelKind): Promise<void> {
  return invoke("open_model_page", { kind });
}

export function modelError(error: unknown): string {
  const code = error instanceof Error ? error.message : String(error);
  const messages: Record<string, string> = {
    INVALID_MODEL_PATH: "채팅 모델 폴더를 찾을 수 없습니다. 설정에서 경로와 모델 파일을 확인해 주세요.",
    PYTHON_UNAVAILABLE: "Python 실행 환경을 찾을 수 없습니다. 설치 안내에서 Python 경로 설정을 확인해 주세요.",
    MLX_UNAVAILABLE: "Python 환경에 MLX-LM을 설치한 뒤 다시 시도해 주세요.",
    ONNX_RUNTIME_UNAVAILABLE: "Python 환경에 ONNX Runtime을 설치한 뒤 다시 시도해 주세요.",
    INVALID_EMBEDDING_PATH: "임베딩 모델을 찾을 수 없습니다. ONNX 파일이나 모델 폴더 경로를 확인해 주세요.",
    EMBEDDING_LOAD_FAILED: "임베딩 모델을 불러오지 못했습니다. ONNX 파일을 확인해 주세요.",
    MODEL_LOAD_FAILED: "모델을 불러오지 못했습니다. MLX 형식의 모델 폴더인지 확인해 주세요.",
    MODEL_NOT_LOADED: "설정에서 채팅 모델을 먼저 불러와 주세요.",
    MESSAGE_TOO_LONG: "메시지가 모델의 처리 한도를 넘었습니다. 내용을 줄여 다시 보내 주세요.",
    INVALID_MESSAGES: "메시지 내용을 확인해 주세요.",
    GENERATION_FAILED: "모델이 응답을 생성하지 못했습니다. 다시 시도해 주세요.",
    WORKER_UNAVAILABLE: "모델 프로세스와 연결이 끊겼습니다. 모델을 다시 불러와 주세요.",
    MODEL_DOWNLOAD_FAILED: "모델을 내려받지 못했습니다. 인터넷 연결과 디스크 여유 공간을 확인한 뒤 다시 시도해 주세요.",
    MODEL_INSTALL_IN_PROGRESS: "이미 모델을 설치하고 있습니다.",
    INSTALL_DIRECTORY_UNAVAILABLE: "기본 모델 폴더에 저장할 수 없습니다. 쓰기 권한과 디스크 여유 공간을 확인해 주세요.",
    INSTALL_DIRECTORY_IN_USE: "기본 폴더에 기존 파일이 있습니다. 해당 모델을 사용할 수 있다면 경로를 직접 입력해 주세요.",
    DEFAULT_MODEL_NOT_INSTALLED: "기본 설치 폴더에서 모델 파일을 찾을 수 없어요.",
    MODEL_REMOVE_FAILED: "모델을 휴지통으로 옮길 수 없었어요. 잠시 뒤 다시 시도해 주세요.",
    MODEL_REPLACE_FAILED: "기본 모델 파일을 교체할 수 없었어요. 잠시 뒤 다시 시도해 주세요.",
    MODEL_PAGE_OPEN_FAILED: "모델 정보 페이지를 열 수 없었어요.",
  };
  return messages[code] ?? "모델 작업에 실패했습니다. 다시 시도해 주세요.";
}
