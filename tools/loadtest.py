"""Concurrent simulator load test (PR9).

Opens N concurrent /ws/simulator sessions, runs the typed booking
scenario in each, and reports per-turn latency percentiles plus
success counts. This exercises the dialog engine + persistence under
concurrency; it does not measure carrier or model latency.

Usage: python tools/loadtest.py --base ws://127.0.0.1:8080 --sessions 20
Requires: pip install websockets
"""

from __future__ import annotations

import argparse
import asyncio
import json
import statistics
import sys
import time

import datetime

SLOTS = ["ten", "ten thirty", "eleven", "five pm"]


def turns_for(idx: int) -> list[str]:
    # Distinct date+slot per session (clinic is closed Sundays) so
    # sessions measure throughput, not slot contention.
    day = datetime.date(2026, 12, 14) + datetime.timedelta(days=idx)
    while day.weekday() == 6:
        day += datetime.timedelta(days=1)
    date = day.isoformat()
    slot = SLOTS[idx % len(SLOTS)]
    return [
        f"book dr rao {date}",
        f"{slot}, my name is Caller{idx}, phone nine eight seven six five four three two one zero, dr rao {date}",
        "yes confirm",
    ]


async def run_session(base: str, idx: int, latencies: list[float]) -> bool:
    import websockets

    async with websockets.connect(base + "/ws/simulator") as ws:
        await ws.send(json.dumps({"type": "start", "language": "en-IN"}))
        # Drain greeting messages until its outcome arrives.
        while True:
            msg = json.loads(await asyncio.wait_for(ws.recv(), timeout=10))
            if msg.get("type") == "outcome":
                break
        booked = False
        for turn in turns_for(idx):
            started = time.perf_counter()
            await ws.send(json.dumps({"type": "text", "text": turn}))
            while True:
                msg = json.loads(await asyncio.wait_for(ws.recv(), timeout=10))
                if msg.get("type") == "outcome":
                    latencies.append((time.perf_counter() - started) * 1000)
                    if msg.get("outcome") == "booked":
                        booked = True
                    break
        await ws.send(json.dumps({"type": "stop"}))
        return booked


async def main_async(base: str, sessions: int) -> int:
    latencies: list[float] = []
    started = time.perf_counter()
    results = await asyncio.gather(
        *[run_session(base, i, latencies) for i in range(sessions)],
        return_exceptions=True,
    )
    elapsed = time.perf_counter() - started
    ok = sum(1 for r in results if r is True)
    errors = [r for r in results if isinstance(r, Exception)]
    print(f"sessions: {sessions}  booked: {ok}  errors: {len(errors)}  wall: {elapsed:.2f}s")
    if errors:
        print(f"first error: {errors[0]!r}", file=sys.stderr)
    if latencies:
        latencies.sort()
        p50 = statistics.median(latencies)
        p95 = latencies[min(len(latencies) - 1, int(len(latencies) * 0.95))]
        print(f"turn latency ms: p50={p50:.1f} p95={p95:.1f} max={latencies[-1]:.1f} n={len(latencies)}")
    return 0 if ok == sessions else 1


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default="ws://127.0.0.1:8080")
    parser.add_argument("--sessions", type=int, default=20)
    args = parser.parse_args()
    return asyncio.run(main_async(args.base, args.sessions))


if __name__ == "__main__":
    raise SystemExit(main())
