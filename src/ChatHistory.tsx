import { useEffect, useRef, useState } from "react";
import type { FormEvent } from "react";
import type { ChatSummary } from "./chatHistoryApi";

type Props = {
  chats: ChatSummary[];
  selectedId: string | null;
  disabled: boolean;
  onSelect: (id: string) => void;
  onRename: (id: string, title: string) => Promise<void>;
  onDelete: (id: string) => Promise<void>;
};

type ChatMenu = { chat: ChatSummary; left: number; top: number };
type ChatAction = { chat: ChatSummary; action: "rename" | "delete" };

export function ChatHistory({ chats, selectedId, disabled, onSelect, onRename, onDelete }: Props) {
  const [menu, setMenu] = useState<ChatMenu | null>(null);
  const [action, setAction] = useState<ChatAction | null>(null);
  const [title, setTitle] = useState("");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);
  const menuTrigger = useRef<HTMLButtonElement>(null);
  const dialogRef = useRef<HTMLDialogElement>(null);

  useEffect(() => {
    if (!menu) return;
    menuRef.current?.querySelector("button")?.focus();
    function onOutsideClick(event: PointerEvent) {
      if (event.target instanceof Node && !menuRef.current?.contains(event.target)) setMenu(null);
    }
    function onEscape(event: KeyboardEvent) {
      if (event.key === "Escape") {
        setMenu(null);
        menuTrigger.current?.focus();
      }
    }
    window.addEventListener("pointerdown", onOutsideClick);
    window.addEventListener("keydown", onEscape);
    return () => {
      window.removeEventListener("pointerdown", onOutsideClick);
      window.removeEventListener("keydown", onEscape);
    };
  }, [menu]);

  useEffect(() => {
    if (action) dialogRef.current?.showModal();
  }, [action]);

  function openMenu(chat: ChatSummary, x: number, y: number, trigger: HTMLButtonElement) {
    if (disabled) return;
    menuTrigger.current = trigger;
    setMenu({
      chat,
      left: Math.max(8, Math.min(x, window.innerWidth - 158)),
      top: Math.max(8, Math.min(y, window.innerHeight - 96)),
    });
  }

  function beginAction(chat: ChatSummary, kind: ChatAction["action"]) {
    setMenu(null);
    setError("");
    setTitle(chat.title);
    setAction({ chat, action: kind });
  }

  async function confirmAction(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!action || saving || (action.action === "rename" && !title.trim())) return;
    setSaving(true);
    setError("");
    try {
      if (action.action === "rename") await onRename(action.chat.id, title);
      else await onDelete(action.chat.id);
      dialogRef.current?.close();
    } catch {
      setError(action.action === "rename" ? "대화 제목을 바꾸지 못했어요." : "대화를 삭제하지 못했어요.");
    } finally {
      setSaving(false);
    }
  }

  return (
    <>
      {chats.length > 0 && (
        <ul className="chat-history" aria-label="대화 목록" onScroll={() => setMenu(null)}>
          {chats.map((chat) => (
            <li key={chat.id}>
              <button
                type="button"
                className="chat-history-item"
                title={chat.title}
                aria-current={selectedId === chat.id ? "true" : undefined}
                disabled={disabled}
                onClick={() => onSelect(chat.id)}
                onContextMenu={(event) => {
                  event.preventDefault();
                  openMenu(chat, event.clientX, event.clientY, event.currentTarget);
                }}
                onKeyDown={(event) => {
                  if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
                  event.preventDefault();
                  const { left, bottom } = event.currentTarget.getBoundingClientRect();
                  openMenu(chat, left, bottom, event.currentTarget);
                }}
              >{chat.title}</button>
            </li>
          ))}
        </ul>
      )}
      {menu && (
        <div className="chat-menu" ref={menuRef} role="group" aria-label="대화 관리" style={{ left: menu.left, top: menu.top }}>
          <button type="button" onClick={() => beginAction(menu.chat, "rename")}>이름 변경</button>
          <button type="button" onClick={() => beginAction(menu.chat, "delete")}>삭제</button>
        </div>
      )}
      {action && (
        <dialog
          ref={dialogRef}
          className="chat-dialog"
          aria-labelledby="chat-dialog-title"
          onClose={() => {
            setAction(null);
            menuTrigger.current?.focus();
          }}
          onCancel={(event) => { if (saving) event.preventDefault(); }}
        >
          <form onSubmit={confirmAction}>
            <h2 id="chat-dialog-title">{action.action === "rename" ? "대화 이름 변경" : "대화 삭제"}</h2>
            {action.action === "rename" ? (
              <input aria-label="대화 제목" value={title} maxLength={80} onChange={(event) => setTitle(event.target.value)} disabled={saving} autoFocus />
            ) : (
              <p>‘{action.chat.title}’ 대화와 메시지를 삭제할까요? 저장된 요약은 설정에 남아요.</p>
            )}
            {error && <p className="error" role="alert">{error}</p>}
            <div className="chat-dialog-actions">
              <button type="button" className="secondary" disabled={saving} onClick={() => dialogRef.current?.close()}>취소</button>
              <button type="submit" className="primary" disabled={saving || (action.action === "rename" && !title.trim())}>
                {action.action === "rename" ? "저장" : "삭제"}
              </button>
            </div>
          </form>
        </dialog>
      )}
    </>
  );
}
