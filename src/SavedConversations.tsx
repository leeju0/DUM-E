import { useEffect, useState } from "react";
import { X } from "lucide-react";
import { deleteTurnSummary, watchSavedMemories } from "./chatHistoryApi";
import type { TurnSummary } from "./chatHistoryApi";
import { desktopAvailable } from "./model";

type RecordList<T> = { status: "loading" } | { status: "error" } | { status: "ready"; records: T[] };

const turnDateFormat = new Intl.DateTimeFormat("ko-KR", { dateStyle: "medium", timeStyle: "short" });

export function SavedConversations() {
  const [state, setState] = useState<RecordList<TurnSummary>>({ status: "loading" });
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    if (desktopAvailable) return watchSavedMemories((records) => {
    setState({ status: "ready", records });
    }, () => {
      setState((current) => current.status === "ready" ? current : { status: "error" });
    });
  }, []);

  async function remove(chatId: string, turnId: number) {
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

  if (!desktopAvailable) return <p className="field-help">아직 저장된 기억이 없어요.</p>;
  if (state.status === "loading") return <p className="field-help" role="status">저장된 기억을 불러오는 중</p>;
  if (state.status === "error") return <p className="field-help" role="status">저장된 기억을 불러오지 못했어요.</p>;
  if (!state.records.length) return <p className="field-help">아직 저장된 기억이 없어요.</p>;

  return (
    <>
      {error && <p className="error" role="alert">{error}</p>}
      <ol className="saved-memories" role="list">
        {state.records.map(({ id, chatId, createdAt, summary, legacy, failed, canDelete }) => (
          <li className="saved-turn" key={id}>
            <div className="saved-turn-header">
              <time dateTime={createdAt}>{turnDateFormat.format(new Date(createdAt))}</time>
              {legacy && <span className="saved-turn-pending">이전 요약</span>}
              {canDelete && (
                <button className="remove-summary" type="button" aria-label="기억 삭제" title="기억 삭제" disabled={deleting} onClick={() => void remove(chatId, id)}>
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
