export type Settings = {
  assistantName: string;
  chatModelPath: string;
  embeddingModelPath: string;
};

export type ModelKind = "chat" | "embedding";

export const modelPathKey = {
  chat: "chatModelPath",
  embedding: "embeddingModelPath",
} as const;

const storageKey = "dum-e.settings";
const modelsDirectory = "~/Library/Application Support/DUM-E/models";

export const defaultSettings: Settings = {
  assistantName: "DUM-E",
  chatModelPath: `${modelsDirectory}/Qwen3-1.7B-MLX-4bit`,
  embeddingModelPath: `${modelsDirectory}/multilingual-e5-small`,
};

export function readSettings(storage: Pick<Storage, "getItem">): Settings {
  try {
    const saved = JSON.parse(storage.getItem(storageKey) ?? "{}") as Partial<Settings> | null;
    return {
      assistantName: (typeof saved?.assistantName === "string" && saved.assistantName.trim()) || defaultSettings.assistantName,
      chatModelPath: typeof saved?.chatModelPath === "string" ? saved.chatModelPath : defaultSettings.chatModelPath,
      embeddingModelPath: typeof saved?.embeddingModelPath === "string" ? saved.embeddingModelPath : defaultSettings.embeddingModelPath,
    };
  } catch {
    return { ...defaultSettings };
  }
}

export function saveSettings(storage: Pick<Storage, "setItem">, settings: Settings): Settings {
  const saved = {
    assistantName: settings.assistantName.trim() || defaultSettings.assistantName,
    chatModelPath: settings.chatModelPath.trim(),
    embeddingModelPath: settings.embeddingModelPath.trim(),
  };
  storage.setItem(storageKey, JSON.stringify(saved));
  return saved;
}

export function saveInstalledModelPath(
  storage: Pick<Storage, "getItem" | "setItem">,
  kind: ModelKind,
  path: string,
): Settings {
  return saveSettings(storage, { ...readSettings(storage), [modelPathKey[kind]]: path });
}
