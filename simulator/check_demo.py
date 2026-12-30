"""Test the local file with Playwright and Chromium. Never serve a port."""

import os
from pathlib import Path
from playwright.sync_api import sync_playwright, expect

import beacon  # Load scene package from the same checkout as the station.
from cuesprocket_scenes import FrameLink


def recovery_trace(power, lost):
    """Sample the production state machine at the browser's 15 Hz steps."""
    link = FrameLink(power)
    reply = None
    confirmed = 0
    for i in range(12):
        now = round(i * 1000 / 15) / 1000
        if reply is not None:
            assert link.accept(reply, now)
            reply = None
            confirmed += 1
        frame = link.expire(now)
        if not link.expected:
            row = bytes([i * 20]) * len(beacon.tracks["tag"].frame_at(0))
            frame = link.prepare(row, now)
        if frame and i != lost:
            reply = link.expected
        op = None if frame is None else "Blackout" if frame[-7] == 2 else "Show"
        yield op, f"{confirmed} ACK / {link.misses} TIMEOUT / {link.resyncs} RECOVERED"


with sync_playwright() as playwright:
    browser = playwright.chromium.launch(executable_path=os.getenv("CUE_CHROME"))
    page = browser.new_page(offline=True, viewport={"width": 360, "height": 780})
    errors = []
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.on(
        "request",
        lambda req: errors.append(req.url) if not req.url.startswith("file:") else None,
    )
    page.goto((Path(__file__).resolve().parents[1] / "docs" / "beacon.html").as_uri())
    assert page.evaluate("document.documentElement.scrollWidth <= innerWidth")
    expect(page.locator("#strip i")).to_have_count(152)
    page.clock.install()
    page.clock.pause_at(page.evaluate("Date.now()+1000"))
    for key, title, duty in [
        ("rfid", "Tag accepted", "25%"),
        ("phone", "Phone accepted", "38%"),
    ]:
        page.locator("#start").dispatch_event("click")
        expect(page.locator("#phone")).to_be_disabled()
        page.clock.fast_forward(300)
        expect(page.locator("#" + key)).to_be_enabled()
        page.locator("#" + key).dispatch_event("click")
        expect(page.locator("#status")).to_have_text(title)
        expect(page.locator("#duty")).to_have_text(duty)
        page.clock.fast_forward(850)
        expect(page.locator("#status")).to_have_text("Choice complete")
        expect(page.locator("#duty")).to_have_text("0%")
    page.set_viewport_size({"width": 1100, "height": 850})
    page.locator("#start").dispatch_event("click")
    page.clock.fast_forward(6010)
    expect(page.locator("#status")).to_have_text("Timed out")

    def click(selector):
        page.locator(selector).dispatch_event("click")

    def steps(n):
        for _ in range(n):
            click("#step")

    assert not errors, errors
    for name, other in [("striplink", "powerlink"), ("powerlink", "striplink")]:
        click("#reset")
        for i, (op, counts) in enumerate(recovery_trace(name == "powerlink", 2)):
            if i == 2:
                click("#" + name + " .drop")
            steps(1)
            expect(page.locator("#" + name + " small")).to_contain_text(counts)
            if op:
                expect(page.locator("#" + name + " output")).to_contain_text(
                    f"{op} {i}"
                )
            expect(page.locator("#" + other + " small")).to_contain_text(
                f"{i} ACK / 0 TIMEOUT"
            )
    click("#reset")
    page.locator("#powerlink input[type=range]").fill("110")
    steps(3)
    expect(page.locator("#powerlink output")).to_contain_text("Timeout")
    click("#reset")
    click("#play")
    page.clock.run_for(510)
    click("#play")
    expect(page.locator("#position")).to_contain_text("Row 1 ")
    page.locator("#striplink input[type=checkbox]").dispatch_event("click")
    steps(10)
    expect(page.locator("#striplink output")).to_contain_text("Link stopped")
    click("#reset")
    steps(34)
    expect(page.locator("#step")).to_be_disabled()
    expect(page.locator("#striplink small")).to_contain_text("32 ACK")
    assert not errors, errors
    print("Offline demo passed in Chromium", browser.version)
    browser.close()
