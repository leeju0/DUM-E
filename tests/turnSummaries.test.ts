import assert from "node:assert/strict";
import { afterEach, test } from "node:test";
import { setImmediate } from "node:timers/promises";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import * as history from "../src/chatHistoryApi.ts";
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
