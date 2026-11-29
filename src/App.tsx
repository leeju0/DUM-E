import { useEffect, useRef, useState } from "react";
import type { FormEvent, KeyboardEvent } from "react";
import { ArrowUp, ArrowUpRight, Download, LoaderCircle, LockKeyhole, Plus, Settings2 } from "lucide-react";
import Markdown from "react-markdown";
import { ChatHistory } from "./ChatHistory";
import { MemoryStatus } from "./MemoryStatus";
import { deleteChat, getChatMessages, listChats, renameChat, saveChatTurn } from "./chatHistoryApi";
import type { ChatSummary } from "./chatHistoryApi";
import { cancelModelInstall, defaultModelInstalled, defaultModels, desktopAvailable, generateReply, getLoadedModel, installModel, loadModel, modelError, openModelPage, removeDefaultModel, unloadModel } from "./model";
import type { DownloadProgress, Message } from "./model";
import { modelPathKey, readSettings, saveInstalledModelPath, saveSettings } from "./settings";
import type { ModelKind, Settings } from "./settings";

type Screen = "chat" | "settings";
type ModelAction = "loading" | "unloading";
type Operation = "sending" | `${ModelAction | "removing"}-${ModelKind}`;
type ModelConfirmation = { kind: ModelKind; action: "remove" | "reinstall" };

const modelLabels = {
  chat: "채팅 모델",
  embedding: "임베딩 모델",
};

function downloadTimeLabel(seconds: number | null) {
  if (seconds === null) return "남은 시간을 계산하고 있어요.";
  if (seconds === 0) return "설치를 마무리하고 있어요.";
  if (seconds < 60) return `약 ${seconds}초 남았어요.`;
  return `약 ${Math.ceil(seconds / 60)}분 남았어요.`;
}

export function App() {
  const [screen, setScreen] = useState<Screen>("chat");
  const [settings, setSettings] = useState(() => readSettings(localStorage));
  const [draft, setDraft] = useState(settings);
  const [chats, setChats] = useState<ChatSummary[]>([]);
  const [selectedChatId, setSelectedChatId] = useState<string | null>(null);
  const [historyBusy, setHistoryBusy] = useState(desktopAvailable);
  const [messages, setMessages] = useState<Message[]>([]);
  const [input, setInput] = useState("");
  const [loadedModels, setLoadedModels] = useState<Record<ModelKind, string | null>>({ chat: null, embedding: null });
  const [installedModels, setInstalledModels] = useState<Record<ModelKind, boolean>>({ chat: false, embedding: false });
  const [operation, setOperation] = useState<Operation | null>(null);
  const [installingKind, setInstallingKind] = useState<ModelKind | null>(null);
  const [installProgress, setInstallProgress] = useState<DownloadProgress>({ percent: 0, remainingSeconds: null });
  const [cancellingInstall, setCancellingInstall] = useState(false);
  const [modelConfirmation, setModelConfirmation] = useState<ModelConfirmation | null>(null);
  const [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const messageEnd = useRef<HTMLDivElement>(null);
  const composer = useRef<HTMLTextAreaElement>(null);
  const busy = operation !== null || historyBusy;
  const loadedPath = loadedModels.chat;

  useEffect(() => {
    if (!desktopAvailable) return;
    for (const kind of ["chat", "embedding"] as const) {
      void getLoadedModel(kind).then((path) => setLoadedModels((current) => ({ ...current, [kind]: path }))).catch(() => {});
      void defaultModelInstalled(kind).then((installed) => setInstalledModels((current) => ({ ...current, [kind]: installed }))).catch(() => {});
    }
  }, []);

  useEffect(() => {
    if (!desktopAvailable) return;
    void listChats()
      .then(setChats)
      .catch(() => setError("저장된 대화 목록을 불러오지 못했어요."))
      .finally(() => setHistoryBusy(false));
  }, []);

  useEffect(() => {
    if (screen === "chat") messageEnd.current?.scrollIntoView({ block: "end" });
  }, [messages, operation, screen]);

  function navigate(next: Screen) {
    setScreen(next);
    setError("");
    setNotice("");
    setModelConfirmation(null);
  }

  function newChat() {
    setSelectedChatId(null);
    setMessages([]);
    setInput("");
    navigate("chat");
  }

  async function openChat(id: string) {
    if (busy) return;
    navigate("chat");
    if (id === selectedChatId) return;
    setHistoryBusy(true);
    try {
      const stored = await getChatMessages(id);
      setSelectedChatId(id);
      setMessages(stored);
      setInput("");
    } catch {
      setError("이 대화를 불러오지 못했어요.");
    } finally {
      setHistoryBusy(false);
    }
  }

  async function updateChatTitle(id: string, title: string) {
    const savedTitle = await renameChat(id, title);
    setChats((current) => current.map((chat) => chat.id === id ? { ...chat, title: savedTitle } : chat));
  }

  async function removeChat(id: string) {
    await deleteChat(id);
    setChats((current) => current.filter((chat) => chat.id !== id));
    if (selectedChatId === id) {
      setSelectedChatId(null);
      setMessages([]);
      setInput("");
    }
  }

  function updateDraft(key: keyof Settings, value: string) {
    setDraft((current) => ({ ...current, [key]: value }));
    setNotice("");
  }

  function persistSettings(): Settings | null {
    setError("");
    setNotice("");
    try {
      const saved = saveSettings(localStorage, draft);
      setSettings(saved);
      setDraft(saved);
      return saved;
    } catch {
      setError("이 환경에서 설정을 저장할 수 없습니다.");
      return null;
    }
  }

  async function changeModel(kind: ModelKind, action: ModelAction) {
    if (busy || installingKind === kind) return;
    const next = action === "loading" ? persistSettings() : settings;
    if (!next) return;
    setError("");
    setNotice("");
    setModelConfirmation(null);
    setOperation(`${action}-${kind}`);
    try {
      const path = action === "loading"
        ? await loadModel(kind, next[modelPathKey[kind]])
        : await unloadModel(kind).then(() => null);
      setLoadedModels((current) => ({ ...current, [kind]: path }));
    } catch (failure) {
      setError(modelError(failure));
      const path = await getLoadedModel(kind).catch(() => null);
      setLoadedModels((current) => ({ ...current, [kind]: path }));
    } finally {
      setOperation(null);
    }
  }

  async function installDefaultModel(kind: ModelKind, replaceExisting = false) {
    if (busy || installingKind || !desktopAvailable) return;
    setError("");
    setNotice("");
    setModelConfirmation(null);
    setCancellingInstall(false);
    setInstallProgress({ percent: 0, remainingSeconds: null });
    setInstallingKind(kind);
    try {
      const path = await installModel(kind, replaceExisting, setInstallProgress);
      setInstalledModels((current) => ({ ...current, [kind]: true }));
      setDraft((current) => ({ ...current, [modelPathKey[kind]]: path }));
      try {
        setSettings(saveInstalledModelPath(localStorage, kind, path));
        setNotice(replaceExisting ? `${modelLabels[kind]}을 새 파일로 교체했어요.` : `${modelLabels[kind]} 설치가 끝났어요.`);
      } catch {
        setError("모델을 설치했습니다. 자동 저장에 실패했습니다. 경로를 확인한 뒤 설정을 다시 저장해 주세요.");
      }
    } catch (failure) {
      if (String(failure) === "MODEL_INSTALL_CANCELLED") {
        setNotice("설치를 취소했어요.");
      } else {
        setError(modelError(failure));
        const installed = await defaultModelInstalled(kind).catch(() => installedModels[kind]);
        setInstalledModels((current) => ({ ...current, [kind]: installed }));
      }
    } finally {
      setCancellingInstall(false);
      setInstallingKind(null);
    }
  }

  async function cancelInstall() {
    setCancellingInstall(true);
    try {
      await cancelModelInstall();
    } catch (failure) {
      setError(modelError(failure));
      setCancellingInstall(false);
    }
  }

  async function removeDefaultInstallation(kind: ModelKind) {
    if (busy || installingKind) return;
    setModelConfirmation(null);
    setError("");
    setNotice("");
    setOperation(`removing-${kind}`);
    try {
      const path = await removeDefaultModel(kind);
      setInstalledModels((current) => ({ ...current, [kind]: false }));
      setLoadedModels((current) => ({ ...current, [kind]: path }));
      setNotice(`기본 ${modelLabels[kind]}을 휴지통으로 옮겼어요.`);
    } catch (failure) {
      setError(modelError(failure));
      const [installed, path] = await Promise.all([
        defaultModelInstalled(kind).catch(() => installedModels[kind]),
        getLoadedModel(kind).catch(() => loadedModels[kind]),
      ]);
      setInstalledModels((current) => ({ ...current, [kind]: installed }));
      setLoadedModels((current) => ({ ...current, [kind]: path }));
    } finally {
      setOperation(null);
    }
  }

  function modelActions(kind: ModelKind) {
    const installing = installingKind === kind;
    const loading = operation === `loading-${kind}`;
    const unloading = operation === `unloading-${kind}`;
    const path = loadedModels[kind];
    const installed = installedModels[kind];
    const model = defaultModels[kind];
    const confirmation = modelConfirmation?.kind === kind ? modelConfirmation.action : null;
    return (
      <>
        <p className="default-model">
          <span>기본 모델</span>
          <a href={model.url} target="_blank" rel="noreferrer" onClick={(event) => {
            if (desktopAvailable) {
              event.preventDefault();
              void openModelPage(kind).catch((failure) => setError(modelError(failure)));
            }
          }}>{model.name}<ArrowUpRight size={12} aria-hidden="true" /></a>
          <span>{model.details}</span>
          {installed && <span className="model-installed">설치됨</span>}
        </p>
        <div className="model-actions">
          <button className="secondary" type="button" disabled={!desktopAvailable || busy || installingKind !== null} onClick={() => installed ? setModelConfirmation({ kind, action: "reinstall" }) : void installDefaultModel(kind)}>
            {installing ? <LoaderCircle size={15} className="spin" /> : <Download size={15} />}
            {installing ? `설치 중 ${installProgress.percent}%` : installed ? "다시 설치" : `기본 ${modelLabels[kind]} 설치`}
          </button>
          <button className="primary" type="button" aria-label={`${modelLabels[kind]} 로드`} disabled={!desktopAvailable || busy || installing || !draft[modelPathKey[kind]].trim()} onClick={() => void changeModel(kind, "loading")}>
            {loading && <LoaderCircle size={15} className="spin" />}{loading ? "로드 중" : "로드"}
          </button>
          <button className="secondary" type="button" aria-label={`${modelLabels[kind]} 언로드`} disabled={!desktopAvailable || busy || installing || !path} onClick={() => void changeModel(kind, "unloading")}>
            {unloading && <LoaderCircle size={15} className="spin" />}{unloading ? "언로드 중" : "언로드"}
          </button>
          {installed && <button className="secondary" type="button" aria-label={`기본 ${modelLabels[kind]} 삭제`} disabled={busy || installingKind !== null} onClick={() => setModelConfirmation({ kind, action: "remove" })}>삭제</button>}
        </div>
        {installing && (
          <div className="install-feedback">
            <progress className="install-progress" value={installProgress.percent} max={100} aria-label={`${modelLabels[kind]} 설치 진행률`} />
            <div className="install-progress-footer">
              <p>{cancellingInstall ? "설치를 취소하고 있어요." : downloadTimeLabel(installProgress.remainingSeconds)}</p>
              <button className="secondary" type="button" disabled={cancellingInstall} onClick={() => void cancelInstall()}>설치 취소</button>
            </div>
          </div>
        )}
        {confirmation && !busy && (
          <div className="model-confirmation">
            <p>{confirmation === "reinstall"
              ? "다운로드가 끝나면 기존 모델을 새 파일로 교체해요. 이전 파일은 휴지통으로 옮겨요."
              : `기본 ${modelLabels[kind]}을 휴지통으로 옮길까요?`}</p>
            <div>
              <button className="secondary" type="button" onClick={() => setModelConfirmation(null)}>취소</button>
              {confirmation === "reinstall" ? (
                <button className="primary" type="button" onClick={() => void installDefaultModel(kind, true)}>다운로드 시작</button>
              ) : (
                <button className="primary" type="button" onClick={() => void removeDefaultInstallation(kind)}>휴지통으로 이동</button>
              )}
            </div>
          </div>
        )}
        {path && <p className="field-help loaded-path" role="status">로드됨 <code>{path}</code></p>}
      </>
    );
  }

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const content = input.trim();
    if (!content || !loadedPath || busy) return;
    const next: Message[] = [...messages, { role: "user", content }];
    setError("");
    setMessages(next);
    setInput("");
    setOperation("sending");
    let generated = false;
    try {
      const context = next.filter((message, index) => (
        message.role === "assistant" ? message.content !== "" : next[index + 1]?.content !== ""
      ));
      const reply = await generateReply(context, settings.assistantName);
      generated = true;
      const chat = await saveChatTurn(selectedChatId, content, reply);
      setSelectedChatId(chat.id);
      setChats((current) => [chat, ...current.filter(({ id }) => id !== chat.id)]);
      setMessages([...next, { role: "assistant", content: reply }]);
    } catch (failure) {
      setMessages(messages);
      setInput(content);
      if (generated) {
        setError("대화를 저장하지 못했어요. 잠시 뒤 다시 보내 주세요.");
      } else {
        setError(modelError(failure));
        const path = await getLoadedModel("chat").catch(() => null);
        setLoadedModels((current) => ({ ...current, chat: path }));
      }
    } finally {
      setOperation(null);
      requestAnimationFrame(() => composer.current?.focus());
    }
  }

  function onComposerKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      event.currentTarget.form?.requestSubmit();
    }
  }

  const status = operation === "loading-chat" ? "채팅 모델 로딩 중" : operation === "unloading-chat" ? "채팅 모델 언로드 중" : loadedPath ? "채팅 모델 준비됨" : "채팅 모델 미로드";
  const logo = <img src="/dum-e.png" alt="" />;

  return (
    <div className="shell">
      <aside className="sidebar">
        <div className="brand">DUM-E</div>
        <button className="new-chat" disabled={busy} onClick={newChat}><Plus size={17} /> 새 채팅</button>
        <ChatHistory
          chats={chats}
          selectedId={screen === "chat" ? selectedChatId : null}
          disabled={busy}
          onSelect={(id) => void openChat(id)}
          onRename={updateChatTitle}
          onDelete={removeChat}
        />
        <button
          className="sidebar-settings"
          aria-pressed={screen === "settings"}
          disabled={busy}
          onClick={() => navigate(screen === "settings" ? "chat" : "settings")}
        ><Settings2 size={17} /> 설정</button>
      </aside>

      <main className="main">
        {(desktopAvailable || screen === "settings" || loadedPath || installingKind || notice) && (
          <header className="topbar">
            {(screen === "settings" || loadedPath) && <span className="model-status" role="status">{status}</span>}
            {screen === "chat" && (installingKind ? (
              <button className="background-install" type="button" disabled={busy} onClick={() => navigate("settings")}>
                {modelLabels[installingKind]} 설치 중 {installProgress.percent}%
              </button>
            ) : notice && <span className="model-status" role="status">{notice}</span>)}
            {desktopAvailable && <MemoryStatus />}
          </header>
        )}

        {screen === "chat" ? (
          <section className="chat" aria-label="채팅">
            <div className="chat-scroll">
              {messages.length === 0 ? (
                <div className="welcome">
                  <img className="welcome-logo" src="/dum-e.png" alt="" />
                  <h1>Hello! DUM-E.</h1>
                </div>
              ) : (
                <div className="messages" aria-live="polite">
                  {messages.map((message, index) => message.content === "" ? null : (
                    <article className={`message ${message.role}`} key={index}>
                      <div className="speaker">{message.role === "assistant" && <span className="message-icon">{logo}</span>}{message.role === "user" ? "나" : settings.assistantName}</div>
                      {message.role === "user" ? <div className="user-bubble">{message.content}</div> : <div className="markdown"><Markdown components={{ a: ({ children }) => <span>{children}</span>, img: ({ alt }) => <span>{alt}</span> }}>{message.content}</Markdown></div>}
                    </article>
                  ))}
                  {operation === "sending" && <span className="responding"><LoaderCircle size={16} className="spin" /> 응답 생성 중</span>}
                  <div ref={messageEnd} />
                </div>
              )}
            </div>
            <form className="composer-area" onSubmit={submit}>
              {error && <p className="error" role="alert">{error}</p>}
              <div className="composer">
                <textarea ref={composer} aria-label="메시지" placeholder={loadedPath ? "메시지 입력" : "채팅 모델을 먼저 불러와 주세요"} value={input} disabled={!loadedPath || busy} onKeyDown={onComposerKeyDown} onChange={(event) => setInput(event.target.value)} rows={2} />
                {loadedPath ? (
                  <button className="send" type="submit" aria-label="메시지 보내기" disabled={busy || !input.trim()}><ArrowUp size={20} /></button>
                ) : (
                  <details className="composer-lock">
                    <summary className="composer-lock-toggle" aria-label="채팅 잠금 안내" title="채팅 잠금 안내"><LockKeyhole size={18} /></summary>
                    <div className="composer-lock-note">
                      <p>설정에서 모델을 불러오면 대화를 시작할 수 있어요.</p>
                      <button type="button" className="primary" onClick={() => navigate("settings")}>설정으로 이동</button>
                    </div>
                  </details>
                )}
              </div>
            </form>
          </section>
        ) : (
          <section className="settings-screen" aria-labelledby="settings-heading">
            <div className="settings-content">
              <h1 id="settings-heading">설정</h1>
              <form onSubmit={(event) => {
                event.preventDefault();
                if (persistSettings()) setNotice("설정을 저장했습니다.");
              }}>
                <div className="settings-group">
                  <label htmlFor="assistant-name">AI를 부를 이름</label>
                  <input id="assistant-name" maxLength={60} placeholder="DUM-E" value={draft.assistantName} disabled={busy} onChange={(event) => updateDraft("assistantName", event.target.value)} />
                </div>
                <div className="settings-group">
                  <label htmlFor="chat-path">채팅 모델 경로</label>
                  <input className="path" id="chat-path" spellCheck={false} placeholder="MLX 모델 폴더 경로" value={draft.chatModelPath} disabled={busy || installingKind === "chat"} onChange={(event) => updateDraft("chatModelPath", event.target.value)} />
                  {modelActions("chat")}
                </div>
                <div className="settings-group">
                  <label htmlFor="embedding-path">임베딩 모델 경로</label>
                  <input className="path" id="embedding-path" spellCheck={false} placeholder="ONNX 파일 또는 모델 폴더 경로" value={draft.embeddingModelPath} disabled={busy || installingKind === "embedding"} onChange={(event) => updateDraft("embeddingModelPath", event.target.value)} />
                  {modelActions("embedding")}
                  {!desktopAvailable && <p className="field-help">모델 설치와 채팅은 데스크톱 앱에서 사용할 수 있습니다.</p>}
                </div>
                {error && <p className="error" role="alert">{error}</p>}
                <div className="settings-footer">
                  <p role="status">{notice}</p>
                  <button className="primary" disabled={busy} type="submit">설정 저장</button>
                </div>
              </form>
            </div>
          </section>
        )}
      </main>
    </div>
  );
}
