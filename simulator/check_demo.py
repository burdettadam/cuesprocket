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


def check_touch(browser, url, mode):
    """Audio must never gate the visual timeline, including on the first tap."""
    mobile = browser.new_page(
        offline=True,
        has_touch=True,
        is_mobile=True,
        viewport={"width": 375, "height": 740},
    )
    errors = []
    mobile.on("pageerror", lambda error: errors.append(str(error)))
    if mode == "pending":
        mobile.add_init_script(
            "Object.defineProperty(AudioContext.prototype,'state',{get:()=> 'suspended'});AudioContext.prototype.resume=()=>new Promise(()=>{})"
        )
    elif mode == "blocked":
        mobile.add_init_script(
            "window.AudioContext = window.webkitAudioContext = undefined"
        )
    elif mode == "frozen":
        mobile.add_init_script(
            "Object.defineProperty(AudioContext.prototype,'currentTime',{get:()=>0})"
        )
    mobile.goto(url)
    expect(mobile.locator("#transmitters > *")).to_have_count(2)
    expect(mobile.locator("#links > *")).to_have_count(2)
    for tx, target, text in [
        ("#coilTx", "#field", "Field off"),
        ("#bleTx", "#broadcast", "TX off"),
    ]:
        mobile.locator(tx).tap()
        expect(mobile.locator(target)).to_have_text(text)
        mobile.locator(tx).tap()
    play = mobile.locator("#launch")
    play.tap()
    expect(play).to_contain_text("Pause")
    mobile.wait_for_function(
        "document.querySelector('#seek').valueAsNumber > .85", timeout=5000
    )
    if mode != "normal":
        expect(mobile.locator("#notice")).to_contain_text("silently")
    play.tap()
    expect(play).to_contain_text("Play")
    mobile.locator("#seek").fill("15.6")
    play.tap()
    expect(play).to_contain_text("Replay", timeout=5000)
    expect(mobile.locator("#radioData")).to_have_text("Lights off")
    expect(mobile.locator("#powerData")).to_contain_text("0%")
    expect(mobile.get_by_role("meter")).to_have_attribute("aria-valuenow", "0")
    expect(mobile.locator("#rgbData")).to_contain_text("ACK 240")
    play.tap()
    mobile.wait_for_function(
        "document.querySelector('#seek').valueAsNumber < 2", timeout=3000
    )
    assert mobile.evaluate("document.documentElement.scrollWidth <= innerWidth")
    assert not errors, errors
    mobile.close()
    print("Touch playback passed", mode)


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
    # Capture the actual source buffer before playback to check impact timing.
    page.evaluate("""() => {
      const start = AudioBufferSourceNode.prototype.start;
      AudioBufferSourceNode.prototype.start = function(...args) {
        const data = this.buffer.getChannelData(0), n = this.buffer.sampleRate / fixture.show.fps;
        window.impactPeaks = fixture.show.bursts.map(([i]) => {
          const peak = j => data.slice(j*n, (j+1)*n).reduce((a,b) => Math.max(a,Math.abs(b)),0);
          return [i, peak(i), i ? peak(i-1) : 0];
        });
        return start.apply(this,args);
      };
    }""")
    launch = page.locator("#launch")
    seek = page.locator("#seek")
    launch.click()
    expect(launch).to_contain_text("Pause")
    page.wait_for_function("document.querySelector('#seek').valueAsNumber > .12")
    launch.click()
    expect(launch).to_contain_text("Play")
    peaks = page.evaluate("window.impactPeaks")
    assert len(peaks) == 17 and all(peak > before for _, peak, before in peaks), peaks
    from harbor import frame, BURSTS
    from cuesprocket_scenes import packet

    meter = page.get_by_role("meter", name="Coil PWM duty")
    expect(meter).to_be_visible()
    expect(page.locator("#lab meter, #lab [role=meter], #duty")).to_have_count(0)

    def check_meter(value):
        expect(meter).to_have_attribute("aria-valuenow", str(value))
        width, fill = meter.evaluate(
            "e => [e.clientWidth, parseFloat(getComputedStyle(e, '::before').width)]"
        )
        assert width > 0 and abs(fill - width * value / 255) < 1

    for index, _, _ in peaks:
        seek.fill(str((index * 100 // 15 + 1) / 100))
        expect(page.locator("#rgbData")).to_contain_text(f"ACK {index}")
        color = next(color for start, _, color, _ in BURSTS if start == index)
        expect(page.locator("#radioData")).to_have_text("RGB #" + color.upper())
        duty = packet(frame(index), True)[1] * 2
        check_meter(duty)
        expect(page.locator("#powerData")).to_have_text(
            f"{round(100 * duty / 255)}% · ACK {index}"
        )
        expect(page.locator("#broadcast")).to_have_text("RGB #" + color.upper())
        expect(page.locator("#field")).to_have_text(
            f"{round(100 * duty / 255)}% PWM duty"
        )
    page.locator("#coilTx").click()
    check_meter(0)
    expect(page.locator("#field")).to_have_text("Field off")
    expect(page.locator("#broadcast")).to_have_text("RGB #" + color.upper())
    page.locator("#coilTx").click()
    page.locator("#bleTx").click()
    expect(page.locator("#broadcast")).to_have_text("TX off")
    expect(page.locator("#field")).to_have_text(f"{round(100 * duty / 255)}% PWM duty")
    expect(page.locator("#rgbData")).to_contain_text(f"ACK {index}")
    page.locator("#bleTx").click()
    expect(page.locator("#broadcast")).to_have_text("RGB #" + color.upper())
    page.locator("#sound").click()
    expect(page.locator("#level")).to_have_text("Muted")
    seek.fill("15.7")
    launch.click()
    expect(launch).to_contain_text("Replay", timeout=10000)
    check_meter(0)
    expect(page.locator("#powerData")).to_contain_text("0% · ACK 240")
    page.locator("#rewind").click()
    expect(seek).to_have_value("0")
    page.locator("#sound").click()
    assert not errors, errors
    page.set_viewport_size({"width": 1100, "height": 850})
    launch.click()
    page.wait_for_function(
        "document.querySelector('#seek').valueAsNumber > .15", timeout=5000
    )
    launch.click()
    expect(launch).to_contain_text("Play")
    page.set_viewport_size({"width": 360, "height": 780})
    page.locator("#lab > summary").click()
    expect(page.locator("#strip i")).to_have_count(152)
    page.clock.install()
    page.clock.pause_at(page.evaluate("Date.now()+1000"))
    seek.fill("0")
    first = packet(frame(0), True)[1] * 2
    for key, title in [
        ("rfid", "Tag accepted"),
        ("phone", "Phone accepted"),
    ]:
        page.locator("#start").dispatch_event("click")
        expect(page.locator("#phone")).to_be_disabled()
        page.clock.fast_forward(300)
        expect(page.locator("#" + key)).to_be_enabled()
        page.locator("#" + key).dispatch_event("click")
        expect(page.locator("#status")).to_have_text(title)
        check_meter(first)
        page.clock.fast_forward(850)
        expect(page.locator("#status")).to_have_text("Choice complete")
        check_meter(first)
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
    for mode in ("normal", "pending", "blocked", "frozen"):
        check_touch(browser, page.url, mode)
    browser.close()
