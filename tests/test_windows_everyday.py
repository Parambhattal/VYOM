"""Everyday Windows requests: web searches, desktop refresh, voice with one key."""

from __future__ import annotations

import asyncio
import base64
import json

import httpx
import pytest

from vyom import instant
from vyom.audio import stt as stt_mod
from vyom.brain.prompt import system_prompt
from vyom.config import Config, default_stt, load_config


@pytest.mark.parametrize(
    ("said", "url"),
    [
        ("search tmkoc on youtube", "https://www.youtube.com/results?search_query=tmkoc"),
        ("Search for tmkoc episode 100 on YouTube.", "https://www.youtube.com/results?search_query=tmkoc+episode+100"),
        ("open youtube and search tmkoc", "https://www.youtube.com/results?search_query=tmkoc"),
        ("play arijit songs on youtube", "https://www.youtube.com/results?search_query=arijit+songs"),
        ("google weather delhi", "https://www.google.com/search?q=weather+delhi"),
        ("search c++ & rust on google", "https://www.google.com/search?q=c%2B%2B+%26+rust"),
    ],
)
def test_web_searches_open_the_results_page(said, url):
    intent = instant.match(said, platform="windows")
    assert intent is not None
    assert instant.plan(intent, 1920, 1080) == [f'open "{url}"']


@pytest.mark.parametrize("said", ["google chrome", "search the inbox for the invoice", "search", "youtube"])
def test_other_phrases_still_go_to_the_model(said):
    intent = instant.match(said, platform="windows")
    assert intent is None or intent.kind != "open" or "search" not in intent.text


def test_refresh_the_computer_is_the_desktop_refresh_on_windows():
    intent = instant.match("refresh the computer", platform="windows")
    assert instant.plan(intent, 1920, 1080) == ["press cmd+d", "wait 400", "press f5"]
    assert instant.match("refresh my pc", platform="windows") is not None
    assert instant.match("refresh the computer", platform="macos") is None


def test_the_windows_app_prompt_has_open_and_presses_return():
    p = system_prompt(platform="windows", app_client=True)
    assert 'open "Name"' in p and "search_query=" in p
    assert "press return in the same turn" in p
    assert "press win+d then press f5" in p
    terminal = system_prompt(platform="windows")
    assert 'open "Name"' not in terminal and "Press win to open Start" in terminal


def test_voice_uses_the_key_you_have(monkeypatch):
    for env in ("OPENAI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY", "OPENROUTER_API_KEY", "VYOM_STT"):
        monkeypatch.delenv(env, raising=False)
    assert default_stt(Config()) == "openai:gpt-4o-mini-transcribe"
    monkeypatch.setenv("OPENROUTER_API_KEY", "k")
    assert default_stt(Config()) == "openrouter:google/gemini-3.1-flash-lite"
    monkeypatch.setenv("GEMINI_API_KEY", "k")
    assert default_stt(Config()).startswith("gemini:")
    monkeypatch.setenv("OPENAI_API_KEY", "k")
    assert default_stt(Config()).startswith("openai:")
    monkeypatch.delenv("OPENAI_API_KEY")
    assert default_stt(Config(stt="whisper-local")) == "whisper-local", "a chosen STT is kept"
    monkeypatch.setenv("VYOM_STT", "openai:whisper-1")
    assert load_config(path=None).stt == "openai:whisper-1"


def test_openrouter_transcribes_with_input_audio(monkeypatch):
    seen = {}

    def handler(request: httpx.Request) -> httpx.Response:
        seen["url"] = str(request.url)
        seen["auth"] = request.headers.get("authorization")
        seen["body"] = json.loads(request.content)
        return httpx.Response(200, json={"choices": [{"message": {"content": " search tmkoc on youtube "}}]})

    transport = httpx.MockTransport(handler)
    monkeypatch.setattr(stt_mod, "client", lambda base: httpx.AsyncClient(transport=transport))
    t = stt_mod.OpenRouterTranscription("", "secret", "https://openrouter.ai/api/v1", "hi")
    pcm = b"\x01\x00" * 2400
    assert asyncio.run(t.transcribe(pcm, 24000)) == "search tmkoc on youtube"
    assert seen["url"] == "https://openrouter.ai/api/v1/chat/completions"
    assert seen["auth"] == "Bearer secret"
    body = seen["body"]
    assert body["model"] == "google/gemini-3.1-flash-lite"
    parts = body["messages"][0]["content"]
    audio = next(p for p in parts if p["type"] == "input_audio")["input_audio"]
    assert audio["format"] == "wav" and base64.b64decode(audio["data"])[:4] == b"RIFF"
    assert "Hindi" in parts[0]["text"]


def test_openrouter_without_a_key_says_so():
    t = stt_mod.make_stt("openrouter:google/gemini-3.1-flash-lite", Config(key_envs={"openrouter": []}))
    assert stt_mod.missing_key(t)
    with pytest.raises(stt_mod.MissingSTTKey):
        asyncio.run(t.transcribe(b"\x00\x00", 24000))


def test_done_is_checked_by_the_planners_vendor_without_an_openai_key(monkeypatch):
    from vyom.config import done_checker

    for env in ("OPENAI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY", "OPENROUTER_API_KEY"):
        monkeypatch.delenv(env, raising=False)
    assert done_checker(Config()) is None, "no key at all: nothing to ask"
    monkeypatch.setenv("OPENROUTER_API_KEY", "k")
    assert done_checker(Config()) == "structured:openrouter:anthropic/claude-haiku-5.5"
    assert done_checker(Config(decider="local")) is None, "a chosen checker is kept"
    monkeypatch.setenv("OPENAI_API_KEY", "k")
    assert done_checker(Config()) is None, "the default checker works with an OpenAI key"


def test_the_done_question_goes_to_the_verifier_and_risk_stays_with_the_decider():
    from test_brain import _live, _screen_moves_after_each_action

    from vyom.decide.fake import FakeDecider

    brain, _, _, _ = _live(['click 100 100\ndone "clicked"\n'], max_turns=2, early_done_threshold=None)
    _screen_moves_after_each_action(brain)
    brain.decider = FakeDecider({"risk": 0, "step_done": 0.1})
    seen = []

    class Verifier(FakeDecider):
        async def decide(self, questions, **kw):
            seen.extend(q.name for q in questions)
            return await super().decide(questions, **kw)

    brain.verifier = Verifier({"step_done": 0.95})
    result = asyncio.run(brain.run("click the button"))
    assert result.status == "done", result.error
    assert "step_done" in seen and "risk" not in seen


def test_voice_moves_on_when_a_service_refuses_the_account(monkeypatch):
    from vyom.config import stt_chain

    for env in ("OPENAI_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY", "OPENROUTER_API_KEY", "VYOM_STT"):
        monkeypatch.delenv(env, raising=False)
    monkeypatch.setenv("OPENAI_API_KEY", "k")
    monkeypatch.setenv("OPENROUTER_API_KEY", "k")
    cfg = Config()
    assert stt_chain(cfg) == ["openai:gpt-4o-mini-transcribe", "openrouter:google/gemini-3.1-flash-lite"]
    # A service the user chose is never followed by another.
    assert stt_chain(Config(stt="groq:whisper-large-v3")) == ["groq:whisper-large-v3"]
    monkeypatch.setenv("VYOM_STT", "openai:gpt-4o-mini-transcribe")
    assert stt_chain(cfg) == ["openai:gpt-4o-mini-transcribe"]

    class Refuses:
        name = "openai:x"
        key_missing = False

        def __init__(self, status):
            self.status = status

        async def transcribe(self, pcm, rate):
            raise RuntimeError(f"STT HTTP {self.status}: quota")

    class Works:
        name = "openrouter:y"
        key_missing = False

        async def transcribe(self, pcm, rate):
            return "open notepad"

    chain = stt_mod.FallbackSTT([Refuses(429), Works()])
    assert asyncio.run(chain.transcribe(b"\x00\x00", 24000)) == "open notepad"
    assert chain.name == "openrouter:y"
    # Not an account problem (a server error): no second service.
    with pytest.raises(RuntimeError, match="HTTP 500"):
        asyncio.run(stt_mod.FallbackSTT([Refuses(500), Works()]).transcribe(b"\x00\x00", 24000))
    # Every service refuses: the first refusal is what the user sees.
    with pytest.raises(RuntimeError, match="HTTP 429"):
        asyncio.run(stt_mod.FallbackSTT([Refuses(429), Refuses(402)]).transcribe(b"\x00\x00", 24000))


def test_a_429_says_limit_or_credit_in_the_bar():
    from vyom.server.session import OVERLAY_CHARS, _transcription_error

    text = _transcription_error("openai:gpt-4o-mini-transcribe", RuntimeError("STT HTTP 429: too many"))
    assert text == "Speech service limit or no credit (429)." and len(text) <= OVERLAY_CHARS


def test_a_strong_model_plans_and_cheaper_ones_stand_in_when_it_is_unavailable():
    """flash-lite could not draw, write long text or send a message reliably:
    the default planner is a strong computer-use model, and OpenRouter falls
    back to cheaper ones instead of failing the task."""
    from vyom.config import DEFAULT_PROVIDER
    from vyom.providers.openrouter import FALLBACK_MODELS, OpenRouterProvider

    assert Config().provider == DEFAULT_PROVIDER == "openrouter:anthropic/claude-sonnet-5.5"
    strong = OpenRouterProvider("anthropic/claude-sonnet-5.5", "k", "https://openrouter.ai/api/v1")
    body = strong.payload([], [], 100)
    assert body["models"] == ["anthropic/claude-sonnet-5.5", *FALLBACK_MODELS]
    cheap = OpenRouterProvider("google/gemini-3.1-flash-lite", "k", "https://openrouter.ai/api/v1")
    assert "models" not in cheap.payload([], [], 100)


def test_the_prompt_says_how_to_send_a_message():
    from vyom.brain.prompt import system_prompt

    prompt = system_prompt(platform="windows")
    assert 'open "WhatsApp"' in prompt and "Type a message" in prompt
    assert "never message someone else" in prompt
