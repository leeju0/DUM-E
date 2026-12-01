import { useEffect, useState } from "react";
import { X } from "lucide-react";
import { deleteTurnSummary, watchSavedChats, watchTurnSummaries } from "./chatHistoryApi";
import type { ChatSummary, TurnSummary } from "./chatHistoryApi";
import { desktopAvailable } from "./model";

type RecordList<T> = { status: "loading" } | { status: "error" } | { status: "ready"; records: T[] };

const turnDateFormat = new Intl.DateTimeFormat("ko-KR", { dateStyle: "medium", timeStyle: "short" });

function SavedTurns({ chatId }: { chatId: string }) {
  const [state, setState] = useState<RecordList<TurnSummary>>({ status: "loading" });
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => watchTurnSummaries(chatId, (records) => {
    setState({ status: "ready", records });
  }, () => {
    setState((current) => current.status === "ready" ? current : { status: "error" });
  }), [chatId]);

  async function remove(turnId: number) {
    setDeleting(true);
    setError("");
    try {
      await deleteTurnSummary(chatId, turnId);
      setState((current) => current.status === "ready"
        ? { ...current, records: current.records.filter(({ id }) => id !== turnId) }
        : current);
    } catch {
      setError("요약 기록을 삭제하지 못했어요.");
    } finally {
      setDeleting(false);
    }
  }

  if (state.status === "loading") return <p className="field-help" role="status">요약을 불러오는 중</p>;
  if (state.status === "error") return <p className="field-help" role="status">요약을 불러오지 못했어요.</p>;
  if (!state.records.length) return <p className="field-help">저장된 요약이 없어요.</p>;

  return (
    <>
      {error && <p className="error" role="alert">{error}</p>}
      <ol className="saved-turns" role="list">
        {state.records.map(({ id, createdAt, summary, legacy, failed, canDelete }) => (
          <li className="saved-turn" key={id}>
            <div className="saved-turn-header">
              <time dateTime={createdAt}>{turnDateFormat.format(new Date(createdAt))}</time>
              {legacy && <span className="saved-turn-pending">이전 요약</span>}
              {canDelete && (
                <button className="remove-summary" type="button" aria-label="요약 기록 삭제" title="요약 기록 삭제" disabled={deleting} onClick={() => void remove(id)}>
                  <X size={15} aria-hidden="true" />
                </button>
              )}
            </div>
            {summary ? (
              <>
                <p><strong>user:</strong> {summary.user}</p>
                {summary.assistant && <p><strong>assistant:</strong> {summary.assistant}</p>}
              </>
            ) : <p className="saved-turn-pending">{failed ? "요약을 만들지 못했어요." : "요약 대기 중"}</p>}
          </li>
        ))}
      </ol>
    </>
  );
}

function SavedChat({ chat }: { chat: ChatSummary }) {
  const [expanded, setExpanded] = useState(false);
  return (
    <details className="saved-chat" onToggle={(event) => setExpanded(event.currentTarget.open)}>
      <summary>{chat.title}</summary>
      {expanded && <SavedTurns chatId={chat.id} />}
    </details>
  );
}

export function SavedConversations() {
  const [state, setState] = useState<RecordList<ChatSummary>>({ status: "loading" });

  useEffect(() => {
    if (desktopAvailable) return watchSavedChats((records) => setState({ status: "ready", records }), () => {
      setState((current) => current.status === "ready" ? current : { status: "error" });
    });
  }, []);

  if (!desktopAvailable) return <p className="field-help">아직 저장된 대화가 없어요.</p>;
  if (state.status === "loading") return <p className="field-help" role="status">저장된 대화를 불러오는 중</p>;
  if (state.status === "error") return <p className="field-help" role="status">저장된 대화를 불러오지 못했어요.</p>;
  if (!state.records.length) return <p className="field-help">아직 저장된 대화가 없어요.</p>;
  return state.records.map((chat) => <SavedChat chat={chat} key={chat.id} />);
}
