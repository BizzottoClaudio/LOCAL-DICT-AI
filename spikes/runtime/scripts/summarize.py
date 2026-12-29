"""Prints Markdown tables from the JSON files written by measure.sh.

usage: summarize.py <results folder>
"""
import json
import sys
from pathlib import Path


def rows(folder, what):
    for path in sorted(Path(folder).glob(f"*-{what}.json")):
        if path.stat().st_size:
            yield path.stem.removesuffix(f"-{what}"), json.loads(path.read_text("utf-8"))


def table(title, header, lines):
    print(f"\n### {title}\n\n| {' | '.join(header)} |\n|{'---|' * len(header)}")
    for line in lines:
        print(f"| {' | '.join(str(cell) for cell in line)} |")


def span(summary):
    return f"{summary['median']:.0f} ({summary['min']:.0f}-{summary['max']:.0f})" if summary else "-"


folder = sys.argv[1]
for what in ("bench", "idle"):
    table(
        what,
        ["run", "init", "load", "first decode", "decode", "p95", "encode/decode last", "reload", "decode after reload", "MiB committed"],
        [
            [
                name, f"{d['backend_init_ms']:.0f}", f"{d['load_first_ms']:.0f}", f"{d['first_decode_ms']:.0f}",
                span(d["decode_ms"]), f"{d['decode_ms']['p95']:.0f}",
                "/".join(f"{d['files'][0]['last_run'][k]:.0f}" for k in ("encode_ms", "decode_ms")),
                span(d["reload_ms"]), span(d["first_decode_after_reload_ms"]),
                d["memory_with_model"]["committed_mib"],
            ]
            for name, d in rows(folder, what)
        ],
    )
table(
    "cancel: median (max) ms, by point of the decode; * = some runs completed anyway",
    ["run", "full", "0%", "10%", "25%", "50%", "75%", "90%"],
    [
        [name, f"{d['full_decode_ms']['median']:.0f}"]
        + [
            (f"{p['latency_ms']['median']:.0f} ({p['latency_ms']['max']:.0f})" if p["latency_ms"] else "-")
            + ("*" if p["completed_anyway"] else "")
            for p in d["points"]
        ]
        for name, d in rows(folder, "cancel")
    ],
)
table(
    "cycles: committed MiB after unload at each sample; device MiB free after unload",
    ["run", "cycles", "s", "load", "decode", "texts", "committed", "resident", "device free"],
    [
        [
            name, d["cycles"], d["total_s"], span(d["load_ms"]), span(d["decode_ms"]), d["distinct_transcripts"],
            " ".join(str(s["unloaded"]["committed_mib"]) for s in d["samples"]),
            " ".join(str(s["unloaded"]["resident_mib"]) for s in d["samples"]),
            " ".join(str(s["device_free_unloaded_mib"]) for s in d["samples"]),
        ]
        for name, d in rows(folder, "cycles")
    ],
)
