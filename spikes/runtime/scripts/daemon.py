"""Measures the four models through the real daemon, on Windows with Vulkan.

usage: daemon.py bench|cycles <model.gguf> <keyword> <file.wav>...

The daemon is target/release/ldictd.exe, built with ldictd/vulkan and
ldictd/scripted. It hears the WAV all at once, up to the keyword, so the times
are those that it writes in its log. Prints a JSON object. The shader cache of
the driver is a temporary directory: that of the system is not touched.

bench   a process that finds the shader cache empty; three more that find it
        full; then 20 sessions per WAV
cycles  $CYCLES times (50) load, transcribe, unload, with the memory of the
        process
"""
import ctypes
import json
import os
import re
import statistics
import subprocess
import sys
import tempfile
from ctypes import wintypes
from pathlib import Path

RELEASE = Path(__file__).resolve().parents[3] / "target/release"


class Daemon:
    def __init__(self, home, wav):
        self.log = Path(home, "logs/ldictd.log")
        self.seen = self.log.stat().st_size if self.log.exists() else 0
        shaders = Path(home, "shaders")
        shaders.mkdir(exist_ok=True)
        self.environment = dict(
            os.environ, LDICT_HOME=str(home), __GL_SHADER_DISK_CACHE_PATH=str(shaders)
        )
        self.process = subprocess.Popen(
            [RELEASE / "ldictd.exe", "--wav", wav],
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=self.environment,
        )
        self.process.stdout.readline()

    def listen(self, *arguments):
        """The exit code, the transcript, and what the log has to say."""
        done = subprocess.run(
            [RELEASE / "ldict.exe", "listen", *arguments],
            capture_output=True, text=True, encoding="utf-8", env=self.environment,
        )
        with open(self.log, encoding="utf-8") as log:
            log.seek(self.seen)
            news = log.read()
            self.seen = log.tell()
        loaded = re.findall(r"loaded .* on (.*) in (\d+) ms", news)
        decoded = re.findall(r"decoded ([\d.]+) s of audio in (\d+) ms", news)
        return {
            "code": done.returncode,
            "text": done.stdout.strip(),
            "device": loaded[0][0] if loaded else None,
            "load_ms": int(loaded[0][1]) if loaded else None,
            "decode_ms": [int(ms) for _, ms in decoded],
            "audio_s": [float(s) for s, _ in decoded],
            "unloaded": "unloading" in news,
        }

    def stop(self):
        self.process.stdin.close()
        self.process.wait(30)


class Memory:
    """What a process holds, in MiB. On Windows nvidia-smi cannot tell."""

    class Item(ctypes.Structure):
        _fields_ = [("name", wintypes.LPWSTR), ("status", wintypes.DWORD), ("value", ctypes.c_longlong)]

    def __init__(self, process):
        self.process, self.pdh = process, ctypes.WinDLL("pdh")
        self.query, self.counter = ctypes.c_void_p(), ctypes.c_void_p()
        self.call("PdhOpenQueryW", None, 0, ctypes.byref(self.query))
        path = f"\\GPU Process Memory(pid_{process.pid}_*)\\Dedicated Usage"
        self.call("PdhAddEnglishCounterW", self.query, path, 0, ctypes.byref(self.counter))

    def call(self, name, *arguments, expected=0):
        status = getattr(self.pdh, name)(*arguments) & 0xFFFFFFFF
        if status != expected:
            raise OSError(f"{name}: {status:#x}")

    def gpu(self):
        self.call("PdhCollectQueryData", self.query)
        size, count, large, more = wintypes.DWORD(), wintypes.DWORD(), 0x400, 0x800007D2
        arguments = [self.counter, large, ctypes.byref(size), ctypes.byref(count)]
        self.call("PdhGetFormattedCounterArrayW", *arguments, None, expected=more)
        buffer = ctypes.create_string_buffer(size.value)
        self.call("PdhGetFormattedCounterArrayW", *arguments, buffer)
        items = ctypes.cast(buffer, ctypes.POINTER(self.Item))
        return round(sum(items[i].value for i in range(count.value)) / 2**20)

    def committed(self):
        counters = (ctypes.c_size_t * 10)()
        handle = wintypes.HANDLE(int(self.process._handle))
        ctypes.WinDLL("psapi").GetProcessMemoryInfo(handle, counters, ctypes.sizeof(counters))
        return round(counters[9] / 2**20)


def summary(values):
    values = sorted(values)
    return {
        "median": statistics.median(values),
        "p95": values[max(0, -(-len(values) * 95 // 100) - 1)],
        "max": values[-1],
        "count": len(values),
    }


def bench(folder, arguments, wavs):
    processes, clips = [], []
    for wav in [wavs[0]] * 4:
        daemon = Daemon(folder, wav)
        processes.append(daemon.listen(*arguments))
        daemon.stop()
    for wav in wavs:
        daemon = Daemon(folder, wav)
        sessions = [daemon.listen(*arguments) for _ in range(21)][1:]
        daemon.stop()
        assert all(s["code"] == 0 for s in sessions), sessions
        times = zip(*(s["decode_ms"] for s in sessions), strict=True)
        clips.append({
            "text": sorted({s["text"] for s in sessions}),
            "segments": [dict(audio_s=s, **summary(t)) for s, t in zip(sessions[0]["audio_s"], times)],
        })
    return {"empty_cache": processes[0], "full_cache": processes[1:], "sessions": clips}


def cycles(folder, arguments, wavs):
    daemon = Daemon(folder, wavs[0])
    texts, loaded, unloaded, committed = set(), [], [], []
    for _ in range(int(os.environ.get("CYCLES", 50))):
        session = daemon.listen(*arguments)
        assert session["code"] == 0, session
        texts.add(session["text"])
        memory = Memory(daemon.process)
        loaded.append(memory.gpu())
        # The model in memory goes away before the next one is looked for.
        other = daemon.listen(*arguments[:-1], str(Path(folder, "none.gguf")))
        assert other["code"] == 6 and other["unloaded"], other
        unloaded.append(memory.gpu())
        committed.append(memory.committed())
    daemon.stop()
    return {"texts": len(texts), "gpu_loaded": loaded, "gpu_unloaded": unloaded, "committed_unloaded": committed}


what, model, keyword, *wavs = sys.argv[1:]
with tempfile.TemporaryDirectory() as folder:
    arguments = ["--stop-keyword", keyword, "--model", str(Path(model).resolve())]
    result = {"bench": bench, "cycles": cycles}[what](folder, arguments, wavs)
print(json.dumps({"model": Path(model).stem, **result}, ensure_ascii=False))
