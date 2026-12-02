import { useEffect, useState } from "react";
import { Check, Pencil, X } from "lucide-react";
import {
  deleteUserProfile,
  updateUserProfile,
  watchUserProfile,
} from "./chatHistoryApi";
import type { UserProfileItem } from "./chatHistoryApi";
import { desktopAvailable } from "./model";

type RecordList =
  | { status: "loading" }
  | { status: "error" }
  | { status: "ready"; records: UserProfileItem[] };

const categoryLabels: Record<string, string> = {
  identity: "기본 정보",
  addressing: "호칭",
  language: "언어",
  tone: "말투",
  preference: "선호",
  value: "가치와 기준",
  work_style: "작업 방식",
  format: "답변 형식",
  constraint: "장기 지침",
};

const tagLabels: Record<string, string> = {
  name: "이름",
  occupation: "직업",
  affiliation: "소속",
  preferred_name: "부를 이름",
  formality: "격식",
  default_language: "기본 언어",
  spending_style: "지출 성향",
  content_taste: "콘텐츠 취향",
  food_taste: "음식 취향",
  color_taste: "색상 취향",
  recurring_interest: "관심 분야",
  priority_criteria: "우선순위 기준",
  risk_tendency: "위험 성향",
  personal_values: "가치관",
  learning_style: "학습 방식",
  decision_style: "의사결정 방식",
  schedule_style: "일정 관리 방식",
  communication_style: "소통 방식",
  answer_format: "선호하는 답변 형식",
};

const kindLabels: Record<UserProfileItem["kind"], string> = {
  explicit: "직접 확인",
  trend: "대화 경향",
  manual: "직접 수정",
};

const dateFormat = new Intl.DateTimeFormat("ko-KR", { dateStyle: "medium", timeStyle: "short" });

export function UserProfile() {
  const [state, setState] = useState<RecordList>({ status: "loading" });
  const [editing, setEditing] = useState<number | null>(null);
  const [draft, setDraft] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  useEffect(() => {
    if (desktopAvailable) return watchUserProfile(
      (records) => setState({ status: "ready", records }),
      () => setState((current) => current.status === "ready" ? current : { status: "error" }),
    );
  }, []);

  function beginEdit(item: UserProfileItem) {
    setEditing(item.id);
    setDraft(item.text);
    setError("");
  }

  async function save(id: number) {
    const text = draft.trim();
    if (!text) return;
    setBusy(true);
    setError("");
    try {
      await updateUserProfile(id, text);
      setState((current) => current.status === "ready" ? {
        ...current,
        records: current.records.map((item) => item.id === id
          ? { ...item, text, kind: "manual", updatedAt: new Date().toISOString() }
          : item),
      } : current);
      setEditing(null);
    } catch {
      setError("사용자 정보를 수정하지 못했어요.");
    } finally {
      setBusy(false);
    }
  }

  async function remove(id: number) {
    setBusy(true);
    setError("");
    try {
      await deleteUserProfile(id);
      setState((current) => current.status === "ready"
        ? { ...current, records: current.records.filter((item) => item.id !== id) }
        : current);
      if (editing === id) setEditing(null);
    } catch {
      setError("사용자 정보를 삭제하지 못했어요.");
    } finally {
      setBusy(false);
    }
  }

  if (!desktopAvailable) return <p className="field-help">아직 저장된 사용자 정보가 없어요.</p>;
  if (state.status === "loading") return <p className="field-help" role="status">사용자 정보를 불러오는 중</p>;
  if (state.status === "error") return <p className="field-help" role="status">사용자 정보를 불러오지 못했어요.</p>;

  return (
    <>
      <p className="field-help profile-help">대화에서 확인한 정보와 선호를 채팅방과 관계없이 활용해요. 항목을 직접 고치거나 지울 수 있어요.</p>
      {error && <p className="error" role="alert">{error}</p>}
      {!state.records.length ? <p className="field-help">아직 저장된 사용자 정보가 없어요.</p> : (
        <ol className="user-profile-list" role="list">
          {state.records.map((item) => (
            <li className="user-profile-item" key={item.id}>
              <div className="user-profile-header">
                <div>
                  <span className="profile-category">{categoryLabels[item.category] ?? item.category}</span>
                  <strong>{item.gist || tagLabels[item.tag] || item.tag}</strong>
                </div>
                <div className="profile-actions">
                  {editing === item.id ? (
                    <button type="button" aria-label="수정 저장" title="수정 저장" disabled={busy || !draft.trim()} onClick={() => void save(item.id)}><Check size={15} /></button>
                  ) : (
                    <button type="button" aria-label="사용자 정보 수정" title="사용자 정보 수정" disabled={busy} onClick={() => beginEdit(item)}><Pencil size={14} /></button>
                  )}
                  <button type="button" aria-label="사용자 정보 삭제" title="사용자 정보 삭제" disabled={busy} onClick={() => void remove(item.id)}><X size={15} /></button>
                </div>
              </div>
              {editing === item.id ? (
                <div className="profile-editor">
                  <textarea aria-label="사용자 정보 내용" value={draft} maxLength={600} rows={3} disabled={busy} onChange={(event) => setDraft(event.target.value)} />
                  <button type="button" className="profile-cancel" disabled={busy} onClick={() => setEditing(null)}>취소</button>
                </div>
              ) : <p>{item.text}</p>}
              <div className="profile-meta">
                <span>{kindLabels[item.kind]}{item.evidenceCount > 1 ? ` · 근거 ${item.evidenceCount}개` : ""}</span>
                <time dateTime={item.updatedAt}>{dateFormat.format(new Date(item.updatedAt))}</time>
              </div>
            </li>
          ))}
        </ol>
      )}
    </>
  );
}
