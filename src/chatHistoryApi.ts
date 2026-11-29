import { invoke } from "@tauri-apps/api/core";
import type { Message } from "./model";

export type ChatSummary = { id: string; title: string };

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
