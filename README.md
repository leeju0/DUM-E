# DUM-E

영화 《아이언맨》에서 토니 스타크가 시키는 일을 부지런히 거들던 로봇 팔 **Dumb-E**. 조금 엉성해도 정이 가는 그 작업실 조수에 영감을 받아, 맥에서 가볍게 말을 걸고 부탁을 건넬 수 있는 로컬 AI 비서 **DUM-E**를 만들었다. [영화 속 Dumb-E 소개](https://d23.com/mcu-robot-roundup/)

<img width="592" height="477" alt="토니 스타크의 작업실 로봇 Dumb-E" src="https://github.com/user-attachments/assets/7da4b4d0-c6fd-4b20-a187-8c646f4b7a42" />

## 지금 할 수 있는 일

- 맥에서 실행되는 AI와 실시간으로 채팅하고, AI를 부를 이름을 바꾼다.
- 저장된 채팅을 이어서 열고 제목을 바꾸거나 삭제한다.
- 채팅방과 관계없이 최신순으로 저장된 기억 요약을 확인하고 지운다. 채팅방을 삭제해도 저장된 요약은 남는다.
- 기본 임베딩 모델을 로드하면 다른 채팅방에 저장된 관련 기억도 불러올 수 있다.
- 대화에서 확인한 사용자 정보와 선호를 채팅방과 관계없이 활용하고, 설정에서 직접 수정하거나 삭제한다.
- 채팅·임베딩 모델을 설치하거나 직접 지정하고, 로드·언로드와 메모리 상태를 확인한다.

## 실행

Apple Silicon Mac에서 Xcode 명령줄 도구, Rust, Node.js 24와 npm, Python 3.10 이상을 준비한다. 프로젝트 폴더에서 다음 명령을 실행한다.

```sh
npm ci
python3 -m venv .venv
.venv/bin/python -m pip install -r backend/requirements.txt
DUME_PYTHON="$PWD/.venv/bin/python" npm run tauri dev
```

이미 의존성이 설치되어 있지만 `npm` 명령을 찾지 못하는 현재 개발 환경에서는 다음 명령으로 실행한다.

```sh
DUME_NODE="$HOME/.cache/codex-runtimes/codex-primary-runtime/dependencies/node/bin/node"
PATH="$HOME/.cargo/bin:$PATH" DUME_PYTHON="$PWD/.venv/bin/python" \
  "$DUME_NODE" node_modules/@tauri-apps/cli/tauri.js dev
```

앱에서 **설정 → 모델 설정 → 기본 채팅 모델 설치**를 누른다. 설치가 끝나면 **채팅 모델 로드**를 누르고 채팅을 시작한다. 채팅방을 넘어 기억을 검색하려면 기본 임베딩 모델도 설치하고 로드한다.

[개발·변경 기록](docs/개발-변경-기록.md)
