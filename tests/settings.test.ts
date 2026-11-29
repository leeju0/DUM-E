import assert from "node:assert/strict";
import { test } from "node:test";
import { readSettings, saveInstalledModelPath, saveSettings } from "../src/settings.ts";

test("restores both model paths exactly and defaults the assistant name", () => {
  const values = new Map<string, string>();
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value); },
  };
  saveSettings(storage, {
    assistantName: "   ",
    chatModelPath: " /Users/me/chat weights ",
    embeddingModelPath: "~/my embeddings/e5.onnx",
  });
  assert.deepEqual(readSettings(storage), {
    assistantName: "DUM-E",
    chatModelPath: "/Users/me/chat weights",
    embeddingModelPath: "~/my embeddings/e5.onnx",
  });
});

test("restores defaults after invalid stored settings", () => {
  const settings = readSettings({ getItem: () => "{" });
  assert.equal(settings.chatModelPath, "~/Library/Application Support/DUM-E/models/Gemma-4-E2B-it-4bit");
  assert.equal(settings.assistantName, "DUM-E");
});

test("finishing a model install preserves settings saved during the download", () => {
  const values = new Map<string, string>();
  const storage = {
    getItem: (key: string) => values.get(key) ?? null,
    setItem: (key: string, value: string) => { values.set(key, value); },
  };
  const configured = saveSettings(storage, {
    assistantName: "두미",
    chatModelPath: "/custom/chat",
    embeddingModelPath: "/custom/embedding",
  });
  saveSettings(storage, {
    ...configured,
    assistantName: "새 이름",
    chatModelPath: "/new/chat",
  });
  saveInstalledModelPath(storage, "embedding", "/installed/embedding");
  assert.deepEqual(readSettings(storage), {
    assistantName: "새 이름",
    chatModelPath: "/new/chat",
    embeddingModelPath: "/installed/embedding",
  });
});
