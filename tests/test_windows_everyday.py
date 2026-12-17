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
    assert done_checker(Config()) == "structured:openrouter:google/gemini-3.1-flash-lite"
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
