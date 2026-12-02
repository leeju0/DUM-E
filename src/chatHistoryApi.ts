import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Message } from "./model";

export type ChatSummary = { id: string; title: string };
export type TurnSummary = {
  id: number;
  chatId: string;
  createdAt: string;
  summary: { user: string; assistant: string } | null;
  legacy: boolean;
  failed: boolean;
  canDelete: boolean;
};
export type UserProfileItem = {
  id: number;
  category: string;
  tag: string;
  gist: string;
  text: string;
  kind: "explicit" | "trend" | "manual";
  evidenceCount: number;
  createdAt: string;
  updatedAt: string;
};

export function listChats(): Promise<ChatSummary[]> {
  return invoke("list_chats");
}

export function getChatMessages(chatId: string): Promise<Message[]> {
  return invoke("get_chat_messages", { chatId });
}

export function saveChatTurn(chatId: string | null, userInput: string, assistantOutput: string): Promise<ChatSummary> {
  return invoke("save_chat_turn", { chatId, userInput, assistantOutput });
}

export function renameChat(chatId: string, title: string): Promise<string> {
  return invoke("rename_chat", { chatId, title });
}

export function deleteChat(chatId: string): Promise<void> {
  return invoke("delete_chat", { chatId });
}

export function deleteTurnSummary(chatId: string, turnId: number): Promise<void> {
  return invoke("delete_turn_summary", { chatId, turnId });
}

export function updateUserProfile(id: number, text: string): Promise<void> {
  return invoke("update_user_profile", { id, text });
}

export function deleteUserProfile(id: number): Promise<void> {
  return invoke("delete_user_profile", { id });
}

function subscribe<T>(
  event: string,
  onEvent: (payload: T, signal: AbortSignal) => void,
  onReady: (signal: AbortSignal) => void,
): () => void {
  const controller = new AbortController();
  const { signal } = controller;
  const registration = listen<T>(event, ({ payload }) => {
    if (!signal.aborted) onEvent(payload, signal);
  }).catch(() => null);

  void registration.then(() => {
    if (!signal.aborted) onReady(signal);
  });

  return () => {
    controller.abort();
    void registration.then((unlisten) => unlisten?.()).catch(() => {});
  };
}

export function watchTurnSummaryStatus(onStatus: (active: boolean) => void): () => void {
  let receivedEvent = false;
  return subscribe<boolean>("turn-summary-status", (active) => {
    receivedEvent = true;
    onStatus(active);
  }, (signal) => {
    if (receivedEvent) return;
    void invoke<boolean>("get_turn_summary_status").then((active) => {
      if (!signal.aborted && !receivedEvent) onStatus(active);
    }).catch(() => {});
  });
}

export function watchTurnSummaries(
  chatId: string,
  onTurns: (turns: TurnSummary[]) => void,
  onError: () => void,
): () => void {
  return watchSummaryRecords(() => invoke<TurnSummary[]>("list_turn_summaries", { chatId }), onTurns, onError, chatId);
}

export function watchSavedChats(onChats: (chats: ChatSummary[]) => void, onError: () => void): () => void {
  return watchSummaryRecords(() => invoke<ChatSummary[]>("list_saved_chats"), onChats, onError);
}

export function watchSavedMemories(
  onMemories: (memories: TurnSummary[]) => void,
  onError: () => void,
): () => void {
  return watchSummaryRecords(() => invoke<TurnSummary[]>("list_saved_memories"), onMemories, onError);
}

export function watchUserProfile(
  onItems: (items: UserProfileItem[]) => void,
  onError: () => void,
): () => void {
  let latestRequest = 0;

  async function refresh(signal: AbortSignal) {
    const request = ++latestRequest;
    try {
      const items = await invoke<UserProfileItem[]>("list_user_profile");
      if (!signal.aborted && request === latestRequest) onItems(items);
    } catch {
      if (!signal.aborted && request === latestRequest) onError();
    }
  }

  return subscribe<null>("user-profile-changed", (_payload, signal) => {
    void refresh(signal);
  }, (signal) => {
    if (latestRequest === 0) void refresh(signal);
  });
}

function watchSummaryRecords<T>(
  load: () => Promise<T>,
  onResult: (result: T) => void,
  onError: () => void,
  chatId?: string,
): () => void {
  let latestRequest = 0;

  async function refresh(signal: AbortSignal) {
    const request = ++latestRequest;
    try {
      const result = await load();
      if (!signal.aborted && request === latestRequest) onResult(result);
    } catch {
      if (!signal.aborted && request === latestRequest) onError();
    }
  }

  return subscribe<string>("turn-summaries-changed", (changedChatId, signal) => {
    if (chatId === undefined || changedChatId === chatId) void refresh(signal);
  }, (signal) => {
    if (latestRequest === 0) void refresh(signal);
  });
}
