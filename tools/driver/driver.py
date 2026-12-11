"""Playwright verification driver (PR8).

Drives the real UI in a real browser:
1. Dashboard loads; admin token connects; tables render.
2. Simulator: typed booking scenario end-to-end; asserts the booking
   reference appears in the conversation and outcome shows booked.
3. Screenshots saved to tools/driver/screenshots/.

Usage:
    PORT=18099 STORE_PATH=/tmp/va.db ADMIN_TOKEN=test ./target/debug/va-server &
    python tools/driver/driver.py --base http://127.0.0.1:18099 --token test

Exits non-zero on any failed assertion. Requires: pip install playwright
&& playwright install chromium
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

SHOTS = Path(__file__).with_name("screenshots")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base", default="http://127.0.0.1:8080")
    parser.add_argument("--token", default="")
    args = parser.parse_args()

    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("error: pip install playwright && playwright install chromium", file=sys.stderr)
        return 4

    SHOTS.mkdir(exist_ok=True)
    failures: list[str] = []

    def check(name: str, condition: bool) -> None:
        print(f"{'PASS' if condition else 'FAIL'}: {name}")
        if not condition:
            failures.append(name)

    with sync_playwright() as pw:
        browser = pw.chromium.launch()
        page = browser.new_page(viewport={"width": 1280, "height": 900})

        # Dashboard
        page.goto(args.base + "/")
        check("dashboard title", "Calling Agent" in page.title())
        if args.token:
            page.fill("#token", args.token)
            page.click("#connect")
            page.wait_for_timeout(800)
            status = page.inner_text("#status")
            check("dashboard connected", "Loaded" in status)
        page.screenshot(path=str(SHOTS / "dashboard.png"))

        # Simulator booking scenario (typed turns)
        page.goto(args.base + "/simulator")
        page.click("#start")
        page.wait_for_selector(".turn.bot", timeout=5000)
        check("greeting shown", "Demo Care Clinic" in page.inner_text("#log"))
        turns = [
            "I want to book an appointment with dr rao tomorrow",
            "ten thirty, my name is Asha, phone nine eight seven six five four three two one zero, dr rao tomorrow",
            "yes confirm",
        ]
        for i, turn in enumerate(turns):
            page.fill("#text", turn)
            page.click("#send")
            page.wait_for_timeout(600)
        log = page.inner_text("#log")
        check("readback shown", "Shall I confirm" in log)
        check("booking reference shown", "APT-" in log)
        outcome = page.inner_text("#outcome")
        check("outcome booked", "booked" in outcome)
        page.screenshot(path=str(SHOTS / "simulator-booking.png"))

        # Emergency scenario in a fresh call
        page.click("#stop")
        page.click("#start")
        page.wait_for_selector(".turn.bot", timeout=5000)
        page.fill("#text", "my father has chest pain, book quickly")
        page.click("#send")
        page.wait_for_timeout(600)
        log = page.inner_text("#log")
        check("emergency script shown", "112" in log)
        check("no booking on emergency", "APT-" not in log.split("chest pain")[-1])
        page.screenshot(path=str(SHOTS / "simulator-emergency.png"))

        browser.close()

    if failures:
        print(f"\n{len(failures)} failure(s): {failures}", file=sys.stderr)
        return 1
    print("\nall driver checks passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
