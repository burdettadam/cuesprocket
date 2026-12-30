"""Test the local file with Playwright and Chromium. Never serve a port."""

import os
from pathlib import Path
from playwright.sync_api import sync_playwright, expect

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
    page.locator("#loss").dispatch_event("click")
    page.clock.run_for(5100)
    expect(page.locator("#trace .ok")).to_have_count(17)
    expect(page.locator("#trace .loss")).to_have_count(2)
    expect(page.locator("#loss")).to_be_enabled()
    assert not errors, errors
    print("Offline demo passed in Chromium", browser.version)
    browser.close()
