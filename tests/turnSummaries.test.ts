import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { setImmediate } from "node:timers/promises";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import * as history from "../src/chatHistoryApi.ts";
import { loadAllModels } from "../src/model.ts";
import type { TurnSummary } from "../src/chatHistoryApi.ts";

Object.defineProperty(globalThis, "window", { value: { crypto: globalThis.crypto } });
afterEach(clearMocks);

test("a live summary status takes precedence over a late initial response", async () => {
  assert.equal(typeof history.watchTurnSummaryStatus, "function");
  const initial = Promise.withResolvers<boolean>();
  mockIPC((command) => {
    assert.equal(command, "get_turn_summary_status");
    return initial.promise;
  }, { shouldMockEvents: true });
  const current: boolean[] = [];
  const stop = history.watchTurnSummaryStatus((status) => current.push(status));

  try {
    await setImmediate();
    await emit("turn-summary-status", false);
    initial.resolve(true);
    await setImmediate();
    assert.deepEqual(current, [false]);
  } finally {
    stop();
    await setImmediate();
  }

  await emit("turn-summary-status", true);
  assert.deepEqual(current, [false]);
});

test("visible history refreshes for its chat and ignores an older pending result", async () => {
  assert.equal(typeof history.watchTurnSummaries, "function");
  const oldTurn: TurnSummary = { id: 1, createdAt: "2026-11-30T07:00:00Z", summary: null, legacy: false, failed: false, canDelete: false };
  const savedTurn: TurnSummary = { ...oldTurn, summary: { user: "질문", assistant: "응답" }, canDelete: true };
  const initial = Promise.withResolvers<TurnSummary[]>();
  const requests: unknown[] = [];
  mockIPC((command, args) => {
    assert.equal(command, "list_turn_summaries");
    requests.push(args);
    return requests.length === 1 ? initial.promise : [savedTurn];
  }, { shouldMockEvents: true });
  const displayed: TurnSummary[][] = [];
  let errors = 0;
  const stop = history.watchTurnSummaries("chat-a", (turns) => displayed.push(turns), () => { errors += 1; });

  try {
    await setImmediate();
    await emit("turn-summaries-changed", "chat-b");
    await setImmediate();
    assert.deepEqual(requests, [{ chatId: "chat-a" }]);

    await emit("turn-summaries-changed", "chat-a");
    await setImmediate();
    initial.resolve([oldTurn]);
    await setImmediate();
    assert.deepEqual(displayed, [[savedTurn]]);
    assert.equal(errors, 0);
  } finally {
    stop();
    await setImmediate();
  }

  await emit("turn-summaries-changed", "chat-a");
  await setImmediate();
  assert.deepEqual(requests, [{ chatId: "chat-a" }, { chatId: "chat-a" }]);
});

test("saved memories refresh as one cross-chat list", async () => {
  assert.equal(typeof history.watchSavedMemories, "function");
  const initial = Promise.withResolvers<TurnSummary[]>();
  const newest: TurnSummary = {
    id: 4,
    chatId: "another-chat",
    createdAt: "2026-12-02T09:00:00Z",
    summary: { user: "최근 질문", assistant: "최근 답변" },
    legacy: false,
    failed: false,
    canDelete: true,
  };
  const calls: string[] = [];
  mockIPC((command) => {
    calls.push(command);
    return calls.length === 1 ? initial.promise : [newest];
  }, { shouldMockEvents: true });
  const displayed: TurnSummary[][] = [];
  const stop = history.watchSavedMemories((records) => displayed.push(records), () => assert.fail("should not fail"));

  try {
    await setImmediate();
    await emit("turn-summaries-changed", "another-chat");
    await setImmediate();
    initial.resolve([]);
    await setImmediate();
    assert.deepEqual(calls, ["list_saved_memories", "list_saved_memories"]);
    assert.deepEqual(displayed, [[newest]]);
  } finally {
    stop();
    await setImmediate();
  }
});

test("user profile refreshes and exposes edit and delete commands", async () => {
  assert.equal(typeof history.watchUserProfile, "function");
  const initial = Promise.withResolvers<history.UserProfileItem[]>();
  const profile: history.UserProfileItem = {
    id: 8,
    category: "format",
    tag: "answer_format",
    gist: "결론 우선형 답변 선호",
    text: "핵심 결론을 먼저 확인하는 경향이 있음.",
    kind: "trend",
    evidenceCount: 2,
    createdAt: "2026-12-02T01:00:00.000Z",
    updatedAt: "2026-12-03T01:00:00.000Z",
  };
  const calls: Array<{ command: string; args: unknown }> = [];
  mockIPC((command, args) => {
    calls.push({ command, args });
    if (command === "list_user_profile") return calls.filter(({ command: name }) => name === command).length === 1
      ? initial.promise
      : [profile];
    return null;
  }, { shouldMockEvents: true });
  const displayed: history.UserProfileItem[][] = [];
  const stop = history.watchUserProfile((items) => displayed.push(items), () => assert.fail("should not fail"));

  try {
    await setImmediate();
    await emit("user-profile-changed", null);
    await setImmediate();
    initial.resolve([]);
    await setImmediate();
    assert.deepEqual(displayed, [[profile]]);
    await history.updateUserProfile(8, "결론과 근거 순서로 답변");
    await history.deleteUserProfile(8);
    assert.deepEqual(calls.slice(-2), [
      { command: "update_user_profile", args: { id: 8, text: "결론과 근거 순서로 답변" } },
      { command: "delete_user_profile", args: { id: 8 } },
    ]);
  } finally {
    stop();
    await setImmediate();
  }
});

test("loads both models together while retaining each result", async () => {
  const calls: Array<{ command: string; args: unknown }> = [];
  mockIPC((command, args) => {
    calls.push({ command, args });
    if (args?.kind === "chat") return "/models/chat";
    throw new Error("embedding failed");
  });

  const results = await loadAllModels({ chat: "/models/chat", embedding: "/models/embedding" });

  assert.deepEqual(calls, [
    { command: "load_model", args: { kind: "chat", path: "/models/chat" } },
    { command: "load_model", args: { kind: "embedding", path: "/models/embedding" } },
  ]);
  assert.equal(results.chat.status, "fulfilled");
  assert.equal(results.embedding.status, "rejected");
});
