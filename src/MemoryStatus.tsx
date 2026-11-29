import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

type MemorySample = {
  system: { usedBytes: number; totalBytes: number } | null;
  modelBytes: number | null;
};

const MIB = 1024 ** 2;
const GIB = 1024 ** 3;

function modelFootprint(bytes: number | null) {
  if (bytes === null) return "—";
  return bytes < GIB ? `${Math.round(bytes / MIB)} MiB` : `${(bytes / GIB).toFixed(2)} GiB`;
}

export function MemoryStatus() {
  const [sample, setSample] = useState<MemorySample | null>(null);

  useEffect(() => {
    let active = true;
    let pending = false;
    async function refresh() {
      if (document.hidden || pending) return;
      pending = true;
      try {
        const next = await invoke<MemorySample>("memory_stats");
        if (active) setSample(next);
      } catch {
        if (active) setSample(null);
      } finally {
        pending = false;
      }
    }

    void refresh();
    const timer = window.setInterval(refresh, 500);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      active = false;
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, []);

  if (!sample) return null;
  const system = sample.system;
  return (
    <div className="memory-status">
      {system && (
        <span className="memory-value">
          통합 메모리 <strong>{(system.usedBytes / GIB).toFixed(1)} / {system.totalBytes / GIB} GiB</strong>
          <span className="memory-bar" aria-hidden="true">
            <span style={{ width: `${system.usedBytes * 100 / system.totalBytes}%` }} />
          </span>
        </span>
      )}
      <span className="memory-value" title="채팅과 임베딩 모델 프로세스의 실제 메모리 사용량">
        모델 메모리 <strong>{modelFootprint(sample.modelBytes)}</strong>
      </span>
    </div>
  );
}
