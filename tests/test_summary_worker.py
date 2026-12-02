import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest

from backend.chat_worker import ChatWorker, WorkerError


LONG_USER = (
    "배포에 앞서 한 번 더 확인해 주세요. 배포 예정일은 2026-11-30이고, "
    "OPS-42에 상태를 공유해 주세요. 이 일정과 요청을 잊지 않도록 기록해 두면 좋겠습니다."
)
SHORT_USER = (
    "2026-11-30 배포 전에 한 번 더 확인하고 OPS-42에 상태를 공유해 달라고 요청함. "
    "배포 일정과 요청을 기록해 두자고 제안함."
)
LONG_ASSISTANT = (
    '원격 설정의 이름은 `max_items`이고 값으로 42를 사용합니다. '
    '화면의 "Queue ready" 문구를 확인한 뒤 https://example.com/status를 살펴보겠습니다. '
    '설정을 바꾸지 않고 이대로 진행하겠습니다.'
)
SHORT_ASSISTANT = (
    '`max_items` 값이 42라고 설명함. "Queue ready" 문구와 https://example.com/status를 확인하고 '
    '설정을 변경하지 않은 상태로 진행하겠다고 말함.'
)


class FakeTokenizer:
    token_count = 120

    def apply_chat_template(self, messages, **kwargs):
        self.messages = messages
        self.options = kwargs
        return [1] * self.token_count


class SummaryWorkerTest(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.cancel_path = Path(self.directory.name) / "summary"
        self.cancel_path.touch()
        self.worker = ChatWorker()
        self.worker.model = object()
        self.worker.tokenizer = FakeTokenizer()

    def summarize(self, user=LONG_USER, assistant=LONG_ASSISTANT, **options):
        return json.loads(self.worker.summarize(user, assistant, str(self.cancel_path), **options))

    def return_model_output(self, output, finish_reason="stop"):
        def generate(model, tokenizer, **kwargs):
            self.generation_options = kwargs
            yield SimpleNamespace(text=output[:20], finish_reason=None)
            yield SimpleNamespace(text=output[20:], finish_reason=finish_reason)

        self.worker.stream_generate = generate

    def test_protocol_routes_summarize_to_the_chat_worker(self):
        request = json.dumps({
            "command": "summarize",
            "userInput": LONG_USER,
            "assistantOutput": LONG_ASSISTANT,
            "cancelPath": str(self.cancel_path),
        })
        result = subprocess.run(
            [sys.executable, "-m", "backend.chat_worker"],
            input=request + "\n", text=True, capture_output=True, check=True, timeout=10,
        )
        self.assertEqual(json.loads(result.stdout), {"error": "MODEL_NOT_LOADED"})

    def test_accepts_reported_role_summaries_that_preserve_details(self):
        expected = {"user": SHORT_USER, "assistant": SHORT_ASSISTANT}
        self.return_model_output(json.dumps(expected, ensure_ascii=False))

        self.assertEqual(self.summarize(), expected)
        self.assertEqual(self.generation_options["max_tokens"], 4096)
        self.assertFalse(self.worker.tokenizer.options["enable_thinking"])
        self.assertEqual(self.worker.tokenizer.messages[0]["role"], "system")
        self.assertIn("understand the exchange from the summaries alone", self.worker.tokenizer.messages[0]["content"])
        self.assertEqual(
            json.loads(self.worker.tokenizer.messages[1]["content"]),
            {"user": LONG_USER, "assistant": LONG_ASSISTANT},
        )

    def test_rejects_pair_if_one_role_drops_or_changes_a_literal(self):
        for changed in (
            SHORT_ASSISTANT.replace("42", "420"),
            SHORT_ASSISTANT.replace("`max_items`", "설정"),
            SHORT_ASSISTANT.replace('"Queue ready"', "문구"),
            SHORT_ASSISTANT.replace("example.com/status", "example.com/other"),
            SHORT_ASSISTANT.replace("42", "42 또는 43"),
        ):
            with self.subTest(changed=changed):
                self.return_model_output(json.dumps({"user": SHORT_USER, "assistant": changed}))
                with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
                    self.summarize()

    def test_preserves_full_fenced_code(self):
        assistant = (
            "Please use the exact code shown in this example with no edits. "
            "The function should stay the same.\n```python\nprint('ready')\n```"
        )
        self.return_model_output(json.dumps({
            "user": SHORT_USER, "assistant": "The assistant advised using the sample code as written.",
        }))

        with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
            self.summarize(assistant=assistant)

    def test_preserves_emails_and_balanced_parentheses_in_urls(self):
        original = (
            "Send the full instructions to release-team@example.com and include the link "
            "https://en.wikipedia.org/wiki/Go_(programming_language) so the team can review it."
        )
        candidate = (
            "The assistant suggested sending instructions and https://en.wikipedia.org/wiki/Go_(programming_language) "
            "to release-team@example.com for review."
        )
        for altered in (candidate.replace("language)", "language"), candidate.replace("release-team", "approvals")):
            self.return_model_output(json.dumps({"user": SHORT_USER, "assistant": altered}))
            with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
                self.summarize(assistant=original)
        self.return_model_output(json.dumps({"user": SHORT_USER, "assistant": candidate}))
        self.assertEqual(self.summarize(assistant=original)["assistant"], candidate)

    def test_inline_notes_preserve_values_without_markdown_list_numbers(self):
        original = (
            "1. 먼저 작업 날짜 2026-12-03을 충분히 확인하고 일정을 기록합니다.\n"
            "2. 준비가 끝나면 17개를 /tmp/models 경로에 두고 담당자에게 알립니다."
        )
        candidate = "2026-12-03 일정 확인 후 17개를 /tmp/models에 두고 담당자에게 알리겠다고 말함."
        self.return_model_output(json.dumps({"user": SHORT_USER, "assistant": candidate}))
        self.assertEqual(self.summarize(assistant=original)["assistant"], candidate)

    def test_accepts_a_json_object_wrapped_in_a_markdown_fence(self):
        expected = {"user": SHORT_USER, "assistant": SHORT_ASSISTANT}
        self.return_model_output(f"```json\n{json.dumps(expected)}\n```")

        self.assertEqual(self.summarize(), expected)

    def test_removes_the_assistant_greeting_while_preserving_a_project_name(self):
        for intro in ("안녕하세요, 저는 DUM-E입니다.\n\n", "안녕하세요! 저는 DUM-E라고 합니다. 😊\n\n"):
            with self.subTest(intro=intro):
                assistant = (
                    intro + "TERMINAL-OPS 프로젝트의 일정을 확인했습니다. 아래 계획을 따릅니다. " + LONG_ASSISTANT
                )
                candidate = "TERMINAL-OPS 프로젝트의 일정을 확인했다고 말함. " + SHORT_ASSISTANT
                self.return_model_output(json.dumps({"user": SHORT_USER, "assistant": candidate}))
                self.assertEqual(self.summarize(assistant=assistant)["assistant"], candidate)

                self.return_model_output(json.dumps({"user": SHORT_USER, "assistant": SHORT_ASSISTANT}))
                with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
                    self.summarize(assistant=assistant)

    def test_removes_a_standalone_assistant_label_before_summarizing(self):
        body = "예약 시간은 오전 10시예요."
        expected = {"user": SHORT_USER, "assistant": "예약 시간이 오전 10시라고 답함."}
        self.return_model_output(json.dumps(expected))

        self.assertEqual(self.summarize(assistant=f"DUM-E\n{body}"), expected)
        self.assertEqual(json.loads(self.worker.tokenizer.messages[1]["content"])["assistant"], body)

    def test_removes_a_leaked_conversation_time_prefix_before_summarizing(self):
        assistant = (
            "[Conversation time: 2026-12-02T15:23:19.454Z]\n"
            "네, 이주영 님. 이름 저장했습니다. 앞으로 어떻게 불러드리면 될까요?"
        )
        expected = {
            "user": "이름이 이주영임을 기억해 달라고 요청함.",
            "assistant": "이주영이라는 이름을 저장했다고 답하고 앞으로의 호칭을 물음.",
        }
        self.return_model_output(json.dumps(expected, ensure_ascii=False))

        self.assertEqual(self.summarize(user="내 이름은 이주영이야 기억해", assistant=assistant), expected)
        source = json.loads(self.worker.tokenizer.messages[1]["content"])
        self.assertNotIn("Conversation time", source["assistant"])

    def test_preserves_the_label_when_referenced_in_the_body(self):
        body = "DUM-E의 테스트가 오전 10시에 시작해요."
        expected = {"user": SHORT_USER, "assistant": "DUM-E 테스트가 오전 10시에 시작한다고 답함."}
        self.return_model_output(json.dumps(expected))

        self.assertEqual(self.summarize(assistant=f"DUM-E\n{body}"), expected)
        self.assertEqual(json.loads(self.worker.tokenizer.messages[1]["content"])["assistant"], body)

    def test_retains_an_assistant_name_when_introducing_itself_is_the_only_content(self):
        candidate = "자신을 DUM-E라고 소개하며 인사함."
        self.return_model_output(json.dumps({"user": SHORT_USER, "assistant": candidate}))

        self.assertEqual(self.summarize(assistant="안녕하세요, 저는 DUM-E입니다.")["assistant"], candidate)

    def test_retains_unquoted_absolute_home_and_relative_paths(self):
        for path, changed in (
            ("/tmp/models", "/tmp/other"),
            ("~/Library/DUM-E/models", "~/Library/DUM-E"),
            ("src/main.rs", "the source file"),
        ):
            with self.subTest(path=path):
                user = f"Verify the files at {path} before continuing with the remaining tasks in this turn."
                self.return_model_output(json.dumps({
                    "user": f"The user asked to check {changed} before continuing.",
                    "assistant": SHORT_ASSISTANT,
                }))
                with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
                    self.summarize(user=user)

    def test_retains_paths_when_only_the_surrounding_punctuation_changes(self):
        user = (
            "Read src/main.rs, /tmp/models, and ~/Library/DUM-E/models. "
            "Please do this before continuing with further tasks."
        )
        candidate = "The user asked to read /tmp/models, ~/Library/DUM-E/models, and src/main.rs before continuing."
        self.return_model_output(json.dumps({"user": candidate, "assistant": SHORT_ASSISTANT}))

        self.assertEqual(self.summarize(user=user)["user"], candidate)

    def test_does_not_replace_a_hyphenated_id_even_when_its_number_matches(self):
        self.return_model_output(json.dumps({
            "user": SHORT_USER.replace("OPS-42", "DEV-42"),
            "assistant": SHORT_ASSISTANT,
        }))

        with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
            self.summarize()

    def test_reports_a_short_english_field_beside_a_long_korean_field(self):
        user = "Keep the introduction conversational."
        reported_user = "The user asked to keep the introduction conversational."
        expected = {"user": reported_user, "assistant": SHORT_ASSISTANT}
        self.return_model_output(json.dumps(expected))

        self.assertEqual(self.summarize(user=user), expected)
        instruction = self.worker.tokenizer.messages[0]["content"]
        self.assertIn('Write the "user" summary in English.', instruction)
        self.assertIn('Write the "assistant" summary in Korean.', instruction)

    def test_rejects_malformed_or_incomplete_model_output(self):
        valid = json.dumps({"user": SHORT_USER, "assistant": SHORT_ASSISTANT})
        for output, reason in (
            ("User summary: inspect the date", "stop"),
            (json.dumps({"user": SHORT_USER, "assistant": None}), "stop"),
            (json.dumps({"user": SHORT_USER, "assistant": ""}), "stop"),
            (json.dumps({"user": SHORT_USER + "\ud800", "assistant": SHORT_ASSISTANT}), "stop"),
            (json.dumps({"user": SHORT_USER, "assistant": SHORT_ASSISTANT, "extra": "x"}), "stop"),
            ('{"user": "duplicate", "user": ' + json.dumps(SHORT_USER)
             + ', "assistant": ' + json.dumps(SHORT_ASSISTANT) + '}', "stop"),
            (valid, "length"),
        ):
            with self.subTest(output=output, reason=reason):
                self.return_model_output(output, finish_reason=reason)
                with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
                    self.summarize()

    def test_rejects_prompt_if_it_exceeds_context_budget_before_generating(self):
        self.worker.tokenizer.token_count = 9217

        with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
            self.summarize()

    def test_summary_can_process_input_larger_than_the_chat_budget(self):
        self.worker.tokenizer.token_count = 6000
        expected = {"user": SHORT_USER, "assistant": SHORT_ASSISTANT}
        self.return_model_output(json.dumps(expected))

        self.assertEqual(self.summarize(), expected)

    def test_chat_streams_before_completion_and_keeps_the_token_limits(self):
        self.worker.tokenizer.token_count = 4096
        self.worker.sampler = object()
        received = []

        def generate(model, tokenizer, *, prompt, max_tokens, **kwargs):
            self.assertEqual(len(prompt), 4096)
            self.assertEqual(max_tokens, 4096)
            yield SimpleNamespace(text="자세한")
            self.assertEqual(received, ["자세한"])
            yield SimpleNamespace(text="")
            yield SimpleNamespace(text=" 답변")

        self.worker.stream_generate = generate
        reply = self.worker.chat([{"role": "user", "content": "설명해줘"}], "DUM-E", received.append)
        self.assertEqual(reply, "자세한 답변")
        self.assertEqual(received, ["자세한", " 답변"])

    def test_chat_sets_the_app_identity_and_uses_the_configured_assistant_name(self):
        self.worker.sampler = object()
        self.return_model_output("저는 DUM-E의 AI 비서 보리예요.")
        self.worker.chat([{"role": "user", "content": "너는 누구야?"}], "보리")

        instruction = self.worker.tokenizer.messages[0]["content"]
        self.assertIn("You are the local AI assistant in the DUM-E app.", instruction)
        self.assertIn('Your configured assistant name is "보리".', instruction)
        self.assertIn("whose creator or developer is being asked about", instruction)

    def test_own_name_lookup_uses_user_statements_from_memory(self):
        self.worker.sampler = object()
        self.return_model_output("박유진님이에요.")
        self.worker.chat(
            [{"role": "user", "content": "너의 창조자인 나의 이름은?"}], "DUM-E",
            memories=[{"user": "자신을 박유진이라고 소개함.", "assistant": "이름을 모른다고 답함."}],
        )
        instruction = self.worker.tokenizer.messages[0]["content"]
        prompt = self.worker.tokenizer.messages[-1]["content"]
        self.assertIn("The current question asks for the user's own name.", instruction)
        self.assertIn("자신을 박유진이라고 소개함.", prompt)
        self.assertNotIn("이름을 모른다고 답함.", prompt)
        self.assertTrue(prompt.endswith("Current user message:\n나의 이름은?"))

    def test_chat_uses_two_recent_turns_and_keeps_relevant_memory_within_the_input_budget(self):
        class BudgetTokenizer(FakeTokenizer):
            def apply_chat_template(self, messages, **kwargs):
                super().apply_chat_template(messages, **kwargs)
                overflow = "TOO_LARGE" in messages[-1]["content"]
                return [1] * (4100 if overflow else 4096)

        self.worker.tokenizer = BudgetTokenizer()
        self.worker.sampler = object()
        self.return_model_output("선호하는 색상은 초록색이에요.")
        messages = [{"role": role, "content": content} for role, content in [
            ("user", "오래된 질문"), ("assistant", "오래된 답"),
            ("user", "앞 질문"), ("assistant", "앞 답"),
            ("user", "직전 질문"), ("assistant", "직전 답"),
            ("user", "내가 선호하는 색상은 뭐야?"),
        ]]
        memories = [{"user": "TOO_LARGE", "assistant": ""}, {"user": "초록색을 선호한다고 말함.", "assistant": ""}]
        self.worker.chat(messages, "DUM-E", memories=memories)
        prompt = self.worker.tokenizer.messages
        self.assertEqual(prompt[1:-1], messages[-5:-1])
        self.assertTrue(prompt[-1]["content"].endswith(messages[-1]["content"]))
        self.assertIn("초록색을 선호한다고 말함.", prompt[-1]["content"])
        self.assertNotIn("TOO_LARGE", prompt[-1]["content"])

    def test_chat_marks_recent_turns_and_saved_memories_with_their_times(self):
        self.worker.sampler = object()
        self.return_model_output("기억을 참고한 답변입니다.")
        self.worker.chat([
            {"role": "user", "content": "지난 약속을 기억해?", "occurredAt": "2026-12-01T03:00:00.000Z"},
            {"role": "assistant", "content": "네, 기억해요.", "occurredAt": "2026-12-01T03:00:00.000Z"},
            {"role": "user", "content": "언제였지?", "occurredAt": "2026-12-02T03:00:00.000Z"},
        ], "DUM-E", memories=[{
            "occurredAt": "2026-11-30T03:00:00.000Z",
            "user": "약속은 12월 3일이라고 말함.",
            "assistant": "확인하겠다고 답함.",
        }])

        prompt = self.worker.tokenizer.messages
        self.assertIn("Timestamps are ISO 8601 UTC metadata", prompt[0]["content"])
        self.assertIn("2026-12-01T03:00:00.000Z", prompt[1]["content"])
        self.assertIn("2026-12-02T03:00:00.000Z", prompt[0]["content"])
        self.assertIn("2026-11-30T03:00:00.000Z", prompt[-1]["content"])

    def test_chat_keeps_current_time_out_of_the_current_user_text(self):
        self.worker.sampler = object()
        self.return_model_output("네, 이주영 님.")
        self.worker.chat([
            {"role": "user", "content": "내 이름은 이주영이야", "occurredAt": "2026-12-02T15:23:19.454Z"},
        ], "DUM-E")

        prompt = self.worker.tokenizer.messages
        self.assertIn("2026-12-02T15:23:19.454Z", prompt[0]["content"])
        self.assertEqual(prompt[-1]["content"], "내 이름은 이주영이야")

    def test_chat_uses_timestamped_user_profile_as_global_context(self):
        self.worker.sampler = object()
        self.return_model_output("이주님은 결론을 먼저 듣는 것을 선호해요.")
        self.worker.chat(
            [{"role": "user", "content": "내가 어떤 답변을 좋아하지?"}],
            "DUM-E",
            profile=[
                {
                    "id": 1, "category": "identity", "tag": "name", "gist": "", "text": "이주",
                    "kind": "explicit", "evidenceCount": 1,
                    "createdAt": "2026-12-02T01:00:00.000Z", "updatedAt": "2026-12-02T01:00:00.000Z",
                },
                {
                    "id": 2, "category": "format", "tag": "answer_format", "gist": "결론 우선형 답변 선호",
                    "text": "핵심 결론을 먼저 확인하는 경향이 있음.", "kind": "trend", "evidenceCount": 2,
                    "createdAt": "2026-12-02T02:00:00.000Z", "updatedAt": "2026-12-03T01:00:00.000Z",
                },
            ],
        )

        instruction = self.worker.tokenizer.messages[0]["content"]
        self.assertIn("Saved user profile", instruction)
        self.assertIn('"tag": "name"', instruction)
        self.assertIn("2026-12-03T01:00:00.000Z", instruction)
        self.assertIn("Prefer explicit and more recently updated profile information", instruction)

    def test_extracts_explicit_user_information_and_preference_observations(self):
        expected = {"items": [
            {
                "action": "add", "basis": "explicit", "category": "identity",
                "tag": "name", "text": "이주",
            },
            {
                "action": "observe", "basis": "explicit", "category": "format",
                "tag": "answer_format", "text": "답변에서 결론을 먼저 듣고 싶다고 밝힘",
            },
        ]}
        self.return_model_output(json.dumps(expected, ensure_ascii=False))

        result = json.loads(self.worker.extract_profile(
            "내 이름은 이주고 답은 항상 결론부터 말해줘",
            [{"id": 4, "category": "language", "tag": "default_language", "text": "한국어"}],
            str(self.cancel_path),
        ))

        self.assertEqual(result, expected)
        self.assertEqual(self.generation_options["max_tokens"], 1200)
        prompt = self.worker.tokenizer.messages
        self.assertIn("Extract user profile operations", prompt[0]["content"])
        self.assertIn("내 이름은 이주", prompt[1]["content"])
        self.assertIn("default_language", prompt[1]["content"])

    def test_profile_extraction_normalizes_a_repeated_category_prefix(self):
        self.return_model_output(json.dumps({"items": [{
            "action": "add", "basis": "explicit", "category": "identity",
            "tag": "identity_name", "text": "이주영",
        }]}, ensure_ascii=False))

        result = json.loads(self.worker.extract_profile(
            "내 이름은 이주영이야 기억해", [], str(self.cancel_path),
        ))

        self.assertEqual(result["items"][0]["tag"], "name")

    def test_profile_extraction_rejects_unsupported_or_unsafe_operations(self):
        invalid_items = [
            {"action": "add", "basis": "inferred", "category": "identity", "tag": "name", "text": "추측"},
            {"action": "observe", "basis": "explicit", "category": "preference", "tag": "invented", "text": "임의"},
            {"action": "delete", "basis": "explicit", "category": "identity", "tag": "name", "text": "남은 값"},
        ]
        for item in invalid_items:
            with self.subTest(item=item):
                self.return_model_output(json.dumps({"items": [item]}, ensure_ascii=False))
                with self.assertRaisesRegex(WorkerError, "^PROFILE_EXTRACTION_UNAVAILABLE$"):
                    self.worker.extract_profile("사용자 정보", [], str(self.cancel_path))

    def test_synthesizes_profile_from_timestamped_observations(self):
        expected = {
            "gist": "결론 우선형 답변 선호",
            "text": "핵심 결론을 먼저 확인하고 세부 근거를 이어서 보는 경향이 있음.",
        }
        self.return_model_output(json.dumps(expected, ensure_ascii=False))

        result = json.loads(self.worker.synthesize_profile(
            "format", "answer_format", [
                {"value": "결론을 먼저 요청함", "basis": "inferred", "occurredAt": "2026-12-02T01:00:00.000Z"},
                {"value": "핵심부터 듣고 싶다고 밝힘", "basis": "explicit", "occurredAt": "2026-12-03T01:00:00.000Z"},
            ], str(self.cancel_path),
        ))

        self.assertEqual(result, expected)
        self.assertEqual(self.generation_options["max_tokens"], 500)
        prompt = self.worker.tokenizer.messages[1]["content"]
        self.assertIn("2026-12-02T01:00:00.000Z", prompt)
        self.assertIn("explicit", prompt)

    def test_short_turn_can_return_a_longer_third_person_summary(self):
        expected = {
            "user": "많이 보고 싶었다고 말함.",
            "assistant": "다시 만나 반갑다는 마음을 표현함.",
        }
        self.return_model_output(json.dumps(expected))

        self.assertEqual(self.summarize("너무보고싶었어~", "다시 만나서 반가워!"), expected)

    def test_accepts_complete_korean_reporting_forms(self):
        for ending in ("요청했다", "설명하였다", "물어보았다", "부탁함", "물음", "문의했다", "물어보았습니다"):
            with self.subTest(ending=ending):
                expected = {"user": f"진행 상황을 알려 달라고 {ending}.", "assistant": SHORT_ASSISTANT}
                self.return_model_output(json.dumps(expected))

                self.assertEqual(self.summarize(user="진행 상황이 궁금해요."), expected)

    def test_accepts_attributed_korean_statements_with_multiple_reporting_verbs(self):
        expected = {
            "user": SHORT_USER,
            "assistant": "피자를 좋아한다는 점을 이해했음을 나타냈습니다. 마르게리타와 치즈 피자를 예시로 들었다.",
        }
        self.return_model_output(json.dumps(expected))
        self.assertEqual(self.summarize(
            assistant="피자를 좋아하시는군요! 마르게리타나 치즈 피자는 어떠세요?",
        ), expected)

    def test_rejects_verbatim_text_and_keyword_fragments(self):
        for candidate in (
            "너무보고싶었어~", '"너무보고싶었어~"', '"너무보고싶었어~"\n라고 말함.',
            '> "너무보고싶었어~"라고 말함.',
            '보고 싶었다고 말함. "너무보고싶었어~"',
            "그리움, 반가움", "기쁨 표현. 감정 질문.",
        ):
            with self.subTest(candidate=candidate):
                self.return_model_output(json.dumps({
                    "user": candidate, "assistant": "다시 만나서 반갑다고 말함.",
                }))
                with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
                    self.summarize("너무보고싶었어~", "다시 만나서 반가워!")

    def test_accepts_attributed_short_quotes_and_canonicalizes_only_the_marks(self):
        user = "너무보고싶었어~"
        assistant = "다시 만나서 반가워！ Γεια σου…"
        expected = {
            "user": '"너무보고싶었어~"라고 말함.',
            "assistant": '다시 만나 반갑다고 말하고 "Γεια σου…"라고 인사함.',
        }
        self.return_model_output(json.dumps({
            "user": expected["user"],
            "assistant": '다시 만나 반갑다고 말하고 “Γεια σου…”라고 인사함.',
        }))

        self.assertEqual(self.summarize(user, assistant), expected)

    def test_rejects_hallucinated_cross_role_and_edited_quotes(self):
        user = "너무보고싶었어~"
        assistant = "다시 만나서 반가워！ Γεια σου…"
        for quote in ("마음이 아팠어", "다시 만나서 반가워！", "너무 보고 싶었어~", "너무보고싶었어!"):
            with self.subTest(quote=quote):
                self.return_model_output(json.dumps({
                    "user": f'"{quote}"라고 말함.', "assistant": "다시 만나 반갑다고 말함.",
                }))
                with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
                    self.summarize(user, assistant)

    def test_accepts_a_quote_excerpt_and_rejects_whole_long_source(self):
        user = "배포 계획을 제안했습니다. " + "외부 공유 전에 승인이 필요합니다. " * 8
        excerpt = '배포 계획을 제안하고 "외부 공유 전에 승인이 필요합니다."라고 말함.'
        self.return_model_output(json.dumps({"user": excerpt, "assistant": SHORT_ASSISTANT}))
        self.assertEqual(self.summarize(user=user)["user"], excerpt)

        self.return_model_output(json.dumps({"user": f'"{user.strip()}"라고 말함.', "assistant": SHORT_ASSISTANT}))
        with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
            self.summarize(user=user)

    def test_archived_source_requires_paraphrase_without_quotes(self):
        paraphrase = "보고 싶었다고 말함."
        for marked in ('"보고 싶었다고" 말함.', '“보고 싶었다고” 말함.', '‘보고 싶었다고’ 말함.'):
            with self.subTest(marked=marked):
                self.return_model_output(json.dumps({"user": marked, "assistant": ""}))
                with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
                    self.summarize("많이 보고 싶었다고 말함.", "", allow_quotes=False)

        self.return_model_output(json.dumps({"user": paraphrase, "assistant": ""}))
        self.assertEqual(
            self.summarize("많이 보고 싶었다고 말함.", "", allow_quotes=False),
            {"user": paraphrase, "assistant": ""},
        )

    def test_does_not_restore_iso_spelling_inside_an_edited_quote(self):
        self.return_model_output(json.dumps({
            "user": '"2026년 12월 3일에 확인"이라고 말함.', "assistant": SHORT_ASSISTANT,
        }))
        with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
            self.summarize(user="2026-12-03에 확인해 주세요.")

    def test_preserves_quotes_inside_source_code_without_allowing_generated_code_quotes(self):
        source = 'Please use the sample `print("ready")`.'
        expected = 'The assistant recommended using `print("ready")` as the sample.'
        self.return_model_output(json.dumps({"user": SHORT_USER, "assistant": expected}))
        self.assertEqual(self.summarize(assistant=source)["assistant"], expected)

        self.return_model_output(json.dumps({"user": SHORT_USER, "assistant": expected + ' Also used `print("fake")`.'}))
        with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
            self.summarize(assistant=source)

    def test_rejects_english_summary_that_remains_in_direct_speech(self):
        self.return_model_output(json.dumps({"user": "I miss you a lot.", "assistant": SHORT_ASSISTANT}))

        with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
            self.summarize(user="I really missed you.")

    def test_rejects_changed_units_and_names(self):
        user = "Alice Kim에게 5 GB 한도와 응답 시간 42 ms를 검토해 달라고 전해 주세요."
        expected = "Alice Kim에게 5 GB 한도와 응답 시간 42 ms를 검토해 달라고 전해 달라고 요청함."
        for altered in (expected.replace("5 GB", "5 MB"), expected.replace("Alice Kim", "Alice Lee")):
            with self.subTest(altered=altered):
                self.return_model_output(json.dumps({"user": altered, "assistant": SHORT_ASSISTANT}))
                with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
                    self.summarize(user=user)

        self.return_model_output(json.dumps({"user": expected, "assistant": SHORT_ASSISTANT}))
        self.assertEqual(self.summarize(user=user)["user"], expected)

    def test_restores_the_source_spelling_of_the_same_iso_date(self):
        user = "2026-12-03에 확인하고 2026-12-21까지 공개는 하지 말아 주세요."
        self.return_model_output(json.dumps({
            "user": "2026년 12월 3일에 확인하고 2026년 12월 21일까지 공개하지 말 것을 요구함.",
            "assistant": SHORT_ASSISTANT,
        }))

        self.assertEqual(
            self.summarize(user=user)["user"],
            "2026-12-03에 확인하고 2026-12-21까지 공개하지 말 것을 요구함.",
        )

    def test_rejects_a_korean_date_that_differs_from_the_source_iso_date(self):
        user = "2026-12-03에 확인해 주세요."
        self.return_model_output(json.dumps({
            "user": "2026년 12월 4일에 확인해 달라고 요청함.", "assistant": SHORT_ASSISTANT,
        }))

        with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
            self.summarize(user=user)

    def test_keeps_missing_assistant_source_empty_without_skipping_user_summary(self):
        expected = {"user": "반갑다고 인사함.", "assistant": ""}
        self.return_model_output(json.dumps(expected))

        self.assertEqual(self.summarize("반가워!", ""), expected)

    def test_rejects_invented_assistant_content_when_source_is_empty(self):
        self.return_model_output(json.dumps({"user": SHORT_USER, "assistant": SHORT_ASSISTANT}))

        with self.assertRaisesRegex(WorkerError, "^SUMMARY_UNAVAILABLE$"):
            self.summarize(assistant="")

    def test_retries_invalid_pair_with_original_source_and_returns_corrected_pair(self):
        expected = {"user": SHORT_USER, "assistant": SHORT_ASSISTANT}
        attempts = []

        def generate(model, tokenizer, **kwargs):
            attempts.append(json.loads(tokenizer.messages[1]["content"]))
            output = "malformed" if len(attempts) == 1 else json.dumps(expected)
            yield SimpleNamespace(text=output, finish_reason="stop")

        self.worker.stream_generate = generate

        self.assertEqual(self.summarize(), expected)
        self.assertEqual(attempts[0], {"user": LONG_USER, "assistant": LONG_ASSISTANT})
        self.assertEqual(attempts[1]["source"], attempts[0])

    def test_converts_polite_declarations_to_reported_prose_and_keeps_titles(self):
        source = "샘플 프로젝트는 실험용입니다. '달빛 (Moon Light)' 같은 예시도 제공할 수 있습니다."
        draft = "샘플은 실험용 프로젝트입니다. '달빛 (Moon Light)'를 예시로 들 수 있다고 말했습니다."
        self.return_model_output(json.dumps({"user": SHORT_USER, "assistant": draft}))

        result = self.summarize(assistant=source)["assistant"]
        self.assertIn("프로젝트라고 설명함", result)
        self.assertIn("달빛 (Moon Light)", result)

    def test_reports_repeated_ambiguous_topic_without_inferring_negation(self):
        self.return_model_output(json.dumps({"user": "해솔이 아니라고 말함.", "assistant": SHORT_ASSISTANT}))

        for user in ("해솔 아냐 해솔", "해솔아나 해솔~"):
            with self.subTest(user=user):
                self.assertEqual(self.summarize(user=user)["user"], f'"{user}"라고 말함.')

        self.return_model_output(json.dumps({"user": "해솔이 아니라고 말함.", "assistant": ""}))
        self.assertEqual(
            self.summarize(user="해솔 아냐 해솔", assistant="", allow_quotes=False)["user"],
            "해솔을 반복해 언급함.",
        )

    def test_retries_only_the_invalid_user_field_and_keeps_the_valid_assistant_field(self):
        user = "문이 열리면~"
        expected_user = "문이 열리는 상황을 언급함."
        outputs = iter((
            {"user": user, "assistant": SHORT_ASSISTANT},
            {"user": expected_user},
        ))
        attempts = []

        def generate(model, tokenizer, **kwargs):
            attempts.append(json.loads(tokenizer.messages[1]["content"]))
            yield SimpleNamespace(text=json.dumps(next(outputs)), finish_reason="stop")

        self.worker.stream_generate = generate

        self.assertEqual(self.summarize(user=user), {"user": expected_user, "assistant": SHORT_ASSISTANT})
        self.assertEqual(attempts[1], {"source": {"user": user}, "required_literals": {"user": []}})

    def test_retry_supplies_required_literals_for_an_invalid_assistant_field(self):
        assistant = '2026-12-03에 "푸른 달(Blue Moon)"을 소개했습니다.'
        expected_assistant = '2026-12-03에 "푸른 달(Blue Moon)"을 소개했다고 설명함.'
        outputs = iter((
            {"user": SHORT_USER, "assistant": "2026-12-03에 곡을 소개했다고 설명함."},
            {
                "assistant": expected_assistant,
                "required_literals": {"assistant": ["푸른 달(Blue Moon)", "2026-12-03"]},
            },
        ))
        attempts = []

        def generate(model, tokenizer, **kwargs):
            attempts.append(json.loads(tokenizer.messages[1]["content"]))
            yield SimpleNamespace(text=json.dumps(next(outputs)), finish_reason="stop")

        self.worker.stream_generate = generate

        self.assertEqual(self.summarize(assistant=assistant), {"user": SHORT_USER, "assistant": expected_assistant})
        self.assertEqual(attempts[1], {
            "source": {"assistant": assistant},
            "required_literals": {"assistant": ["푸른 달(Blue Moon)", "2026-12-03"]},
        })

    def test_cancellation_during_retry_preserves_the_cancellation_error(self):
        attempts = []

        def generate(model, tokenizer, *, prompt_progress_callback, **kwargs):
            attempts.append(True)
            if len(attempts) == 2:
                self.cancel_path.unlink()
                prompt_progress_callback(1, 2)
            yield SimpleNamespace(text="malformed", finish_reason="stop")

        self.worker.stream_generate = generate
        with self.assertRaisesRegex(WorkerError, "^SUMMARY_CANCELLED$"):
            self.summarize()

    def test_missing_sentinel_cancels_before_prompt_is_encoded(self):
        self.cancel_path.unlink()
        self.worker.tokenizer = None

        with self.assertRaisesRegex(WorkerError, "^SUMMARY_CANCELLED$"):
            self.summarize()

    def test_missing_sentinel_during_prefill_cancels(self):
        def generate(model, tokenizer, *, prompt_progress_callback, **kwargs):
            self.cancel_path.unlink()
            prompt_progress_callback(1, 2)
            self.fail("The generator continued after the prompt progress callback")
            yield

        self.worker.stream_generate = generate
        with self.assertRaisesRegex(WorkerError, "^SUMMARY_CANCELLED$"):
            self.summarize()

    def test_cancellation_closes_stream_without_consuming_another_chunk(self):
        closed = []

        def generate(model, tokenizer, **kwargs):
            try:
                yield SimpleNamespace(text='{"user":', finish_reason=None)
                self.cancel_path.unlink()
                yield SimpleNamespace(text='"partial"', finish_reason=None)
                self.fail("The cancelled stream yielded another chunk")
            finally:
                closed.append(True)

        self.worker.stream_generate = generate
        with self.assertRaisesRegex(WorkerError, "^SUMMARY_CANCELLED$"):
            self.summarize()
        self.assertEqual(closed, [True])
