# DUM-E 1단계 설계

## 1. 개발 목표

DUM-E는 macOS에서 동작하는 경량 로컬 AI 비서다. 서비스 이름과 AI의 기본 이름은 모두 **DUM-E**다. 사용자는 설정에서 AI를 부를 이름을 지정할 수 있다. 이 설정은 AI 이름에 적용된다.

1단계의 목표는 로컬 채팅, 대화 내역 저장, 요약, 과거 대화 검색을 활용한 응답 생성(RAG)이다. 2026년 12월 1일 기준으로 같은 채팅방의 최근 대화를 활용한 응답, 실시간 스트리밍, 대화 저장과 턴별 요약이 동작한다. 임베딩 모델을 설치하고 로드할 수 있으며, 임베딩 생성과 과거 대화 검색은 후속 범위다.

## 2. 언어 설계 규칙

- 기획서, 설치·실행 안내, 개발·변경 기록 등 프로젝트 문서는 한국어로 작성한다. 제품명, 모델명, 명령어, 파일명, 코드 식별자는 원래 표기를 사용한다.
- 코드 식별자, 프로세스 간 통신의 키·명령·이벤트 이름, 설정 키, 오류 코드, 내부 로그, 모델에 전달하는 시스템 지시는 영어로 작성한다.
- 사용자 입력, 대화 기록, 검색된 과거 대화, 설정에서 지정한 AI 이름은 입력된 언어 그대로 처리한다. 한국어 채팅을 지원하며 응답도 대화 언어에 맞춘다.

## 3. 모델과 개발 환경

대상 환경은 Apple Silicon ARM64 기반 MacBook Air M2, 통합 메모리 8GB, SSD 여유 공간 약 200GB, macOS다.

| 용도 | 모델 | 실행 환경과 설정 |
|---|---|---|
| 채팅 | Gemma 4 E2B IT | MLX-LM, 4비트 양자화, 약 3.58 GB |
| 임베딩 | multilingual-e5-small | ONNX Runtime, FP32 ONNX, 384차원, 최대 512토큰 |

설정에서 기본 모델을 각각 설치할 수 있다. 임베딩은 공식 저장소의 FP32 ONNX 버전을 먼저 제공한다. 설치 이후에는 로컬 파일을 재사용하며 중복 다운로드를 방지한다. 이미 설치한 모델은 경로를 직접 지정할 수 있다.

모델 설치 경로는 `~/Library/Application Support/DUM-E/models/`다. Rust가 파일을 내려받아 검증하고, 모델을 로드할 때 설정된 경로를 Python 사이드카에 전달한다. `~`는 앱을 실행하는 사용자의 홈 디렉터리다.

| 용도 | `models/` 아래 폴더 |
|---|---|
| 채팅 | `Gemma-4-E2B-it-4bit/` |
| 임베딩 | `multilingual-e5-small/` |

- [채팅 모델](https://huggingface.co/mlx-community/gemma-4-e2b-it-4bit)
- [임베딩 모델](https://huggingface.co/intfloat/multilingual-e5-small) · [ONNX 파일](https://huggingface.co/intfloat/multilingual-e5-small/tree/main/onnx)

## 4. 기술 구성과 프로세스

| 구성 | 기술 |
|---|---|
| 데스크톱 앱 | Tauri 2, Rust |
| 화면 | React, TypeScript, CSS |
| 모델 실행 | Python 사이드카 |
| 프로세스 간 통신 | Tauri IPC, JSON Lines |
| 모델 추론과 임베딩 모델 로드 | MLX-LM, ONNX Runtime |
| 대화와 요약 저장 | SQLite |

React 화면은 Tauri IPC를 통해 Rust에 요청한다. Rust는 대화 목록, 원문, 요약을 SQLite에 저장하고 Python 사이드카의 표준 입력과 표준 출력으로 JSON Lines 메시지를 주고받는다. Python은 채팅과 요약 추론, 임베딩 모델의 ONNX Runtime 세션을 담당한다.

사용자가 모델을 로드할 때 Rust가 역할별 Python 프로세스를 시작한다. 모델을 언로드하거나 앱을 종료할 때 해당 프로세스를 종료한다. 로드한 모델은 요청 간에 재사용한다. Python의 표준 출력은 IPC 메시지 전송에 사용하고 일반 로그는 표준 오류로 보낸다.

FastAPI, HTTP 서버, WebSocket, 별도 언어 모델 서빙 서버와 벡터 데이터베이스 서버는 사용하지 않는다.

## 5. 언어 모델 기본 설정

| 항목 | 값 |
|---|---|
| 모델 | Gemma 4 E2B IT MLX 4-bit |
| 채팅 입력 한도 | 4,096토큰 |
| 채팅 출력 한도 | 4,096토큰 |
| 생성 온도 | 0.3 |
| 사고 모드 | 끔 |
| 실시간 스트리밍 | 켬 |

모델의 채팅 템플릿을 사용한다. 시스템 지시, 같은 채팅방의 최근 대화, 새 사용자 입력을 입력 한도 안에 맞춘다. 한도를 넘으면 가장 오래된 턴부터 제외하므로 전달하는 턴 수는 메시지 길이에 따라 달라진다. 생성 조각은 Tauri 채널을 통해 같은 답변 칸에 이어 붙이며, 응답 앞의 추론 태그와 그 안의 내용은 화면과 저장에서 제외한다.

## 6. 대화 저장

SQLite에서 한 번의 사용자 입력과 모델 응답을 하나의 대화 단위로 저장한다.

| 테이블 | 필드 |
|---|---|
| `sessions` | `id TEXT PRIMARY KEY`, `title TEXT`, `created_at DATETIME`, `updated_at DATETIME` |
| `interactions` | `id INTEGER PRIMARY KEY`, `session_id TEXT`, `user_input TEXT`, `assistant_output TEXT`, `created_at DATETIME` |
| `saved_turn_summaries` | `interaction_id INTEGER PRIMARY KEY`, `chat_id TEXT`, `chat_title TEXT`, `turn_created_at DATETIME`, `user_summary TEXT`, `assistant_summary TEXT`, `summary_format INTEGER`, `created_at DATETIME` |
| `excluded_turn_summaries` | `interaction_id INTEGER PRIMARY KEY` |

응답이 끝나면 한 턴을 저장한다. 채팅 모델이 쉬는 동안 해당 턴의 입력과 출력만 보내 요약을 작성한다. 요약 입력은 9,216토큰, 출력은 4,096토큰까지 허용한다. 발화자가 무엇을 말하거나 요청했는지 서술하면서 수치, 날짜, 경로, 고유 이름과 요구사항을 보존한다. 새 채팅 요청이 오면 진행 중인 요약을 중단하고 이후 대기 중인 턴부터 처리한다. 시간은 UTC로 저장하고 화면에서 현지 시간으로 표시한다.

요약은 채팅방 키, 제목, 턴 시간을 함께 보관한다. 채팅방을 삭제해도 이미 생성된 요약은 저장된 대화에 남는다. 사용자가 X로 지운 요약은 제외 기록으로 표시해 다시 생성하지 않는다. 채팅방의 원본이 삭제되면 해당 제외 기록도 삭제한다.

요약 문장 속 인용은 해당 발화자의 원문과 공백·문장부호까지 일치해야 한다. 원문이 남은 이전 요약은 모델을 로드하면 새 형식으로 다시 작성한다. 검증에 실패하면 다음 모델 로드 시 재시도한다. 기존 요약이 있으면 **이전 요약**으로 표시하고, 표시할 요약이 없는 턴은 실패 상태를 알린다. 원문이 사라지고 이전 요약만 남은 기록은 보존한다.

## 7. 과거 대화 검색 계획

1. 저장한 사용자 입력과 모델 응답을 하나의 문자열로 합친다.
2. 앞에 `passage: `를 붙여 multilingual-e5-small로 임베딩을 만든다. 입력이 512토큰을 넘으면 사용자 입력을 우선 보존한다.
3. 임베딩을 L2 정규화한 뒤 SQLite에 저장한다.
4. 새 사용자 입력 앞에 `query: `를 붙여 검색용 임베딩을 만든다.
5. NumPy로 저장한 벡터 전체를 대상으로 코사인 유사도를 계산하고 기준을 넘는 상위 3건까지 찾는다. 유사도 기준은 테스트로 조정한다.
6. 최근 대화와 중복되는 항목을 제외하고 검색 결과를 모델 문맥에 넣는다. 과거 모델 응답은 참고용 대화 기록으로 취급한다.

1단계에서는 FAISS, ChromaDB와 별도 벡터 데이터베이스를 사용하지 않는다.

## 8. 화면과 설정

- 아이보리 톤의 채팅 화면에 로고와 `Hello! DUM-E.`를 표시한다. 사이드바에는 최근 대화 순으로 목록을 두고 하단에 설정을 배치한다.
- 채팅은 Markdown으로 표시하고, 모델을 로드할 때까지 입력을 잠근다. 잠금 안내에서 모델 설정으로 이동할 수 있다.
- **시스템 설정**에서 AI 이름을 지정하고, **모델 설정**에서 모델 경로와 설치·로드 상태를 관리한다. **저장된 대화**에서 채팅방별 요약을 보고 삭제할 수 있다.
- 상단에 통합 메모리와 모델 프로세스의 메모리 사용량을 표시한다. 요약이 실행되는 동안에는 **기억 정리 중**을 표시한다.
- 메뉴바 상주, 응답 생성 중단, 다크 모드, macOS 잠자기 연동은 후속 범위다.

## 9. 프로젝트 구조

```text
project/
├── src/
│   ├── App.tsx
│   ├── ChatHistory.tsx
│   ├── SavedConversations.tsx
│   └── styles.css
├── src-tauri/
│   ├── src/
│   │   ├── main.rs
│   │   ├── model.rs
│   │   ├── install.rs
│   │   ├── chat_history.rs
│   │   ├── turn_summary.rs
│   │   └── memory.rs
│   └── tauri.conf.json
├── backend/
│   ├── chat_worker.py
│   └── requirements.txt
├── tests/
├── README.md
├── DUM-E-1단계-설계.md
└── 개발-변경-기록.md
```

모델은 3절에 명시한 경로에 설치한다. 대화 데이터는 앱 데이터 디렉터리의 `chats.sqlite3`에 보관한다.

## 10. 남은 개발 순서

1. multilingual-e5-small로 임베딩을 생성하고 SQLite에 저장한다.
2. 코사인 유사도로 과거 대화를 검색하고 결과를 모델 문맥에 넣는다.
3. 메뉴바 상주와 백그라운드 실행을 구현한다.
4. 전체 기능을 검증하고 메모리 사용량을 측정한다.

## 11. 검증과 완료 조건

- 한국어로 여러 차례 대화를 이어갈 수 있고 응답 토큰이 실시간으로 표시된다.
- AI를 부를 이름을 설정에서 바꿀 수 있다.
- 앱 재실행 후에도 대화가 유지된다. 채팅방을 삭제한 뒤 저장된 요약을 열 수 있고, X로 지운 요약은 다시 생성되지 않는다.
- 사용자와 어시스턴트의 직접 인용은 각자의 원문과 일치한다. 요약 도중 새 메시지를 보내면 채팅을 먼저 처리한다.
- 관련 과거 대화를 의미로 검색할 수 있고 모델이 검색 결과를 응답에 활용한다.
- 임베딩을 추가한 뒤에는 채팅방 삭제 시 연결된 임베딩을 삭제한다.
- 메뉴바에서 창을 다시 열 수 있고 앱과 사이드카가 정상 종료된다.
- 모델 최초 로딩 이후 인터넷 없이 채팅과 과거 대화 검색이 동작한다.
- M2 8GB 환경에서 메모리 사용량, 첫 토큰까지 걸린 시간, 초당 생성 토큰 수, 임베딩 생성 시간과 검색 시간을 측정한다.
- 개발 환경 설정부터 실제 앱 실행까지 검증하고 설치 및 실행 방법을 `README.md`에 한국어로 작성한다.

## 12. 향후 확장

- 2단계는 OpenJarvis와 ReAct 반복 실행을 다룬다.
- 3단계는 Playwright와 외부 도구 연동을 다룬다.
- 4단계는 기억 추출·통합·갱신을 다룬다.
- 5단계는 Whisper 음성 인식, 음성 합성, 호출어 감지를 다룬다.

## 13. 참고 문서

- [Tauri](https://v2.tauri.app/) · [사이드카](https://v2.tauri.app/develop/sidecar/) · [메뉴바](https://v2.tauri.app/learn/system-tray/)
- [MLX-LM](https://github.com/ml-explore/mlx-lm)
- [ONNX Runtime](https://onnxruntime.ai/)
- [SQLite](https://www.sqlite.org/)
- [NumPy](https://numpy.org/)
