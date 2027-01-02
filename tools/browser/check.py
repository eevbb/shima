"""Browser checks for the shima UI.

Builds shima (unless --no-build), starts it on a throwaway data directory
with a mock provider, seeds characters, chats, presets, lorebooks and
personas through the API, then drives every page in headless Chromium at a
desktop and a phone size. It:

- screenshots each page (whole length) into the output directory;
- fails on console errors, uncaught exceptions and failed requests;
- runs layout checks on every page: nothing sticks out sideways, icon
  buttons are square, side-by-side fields line up;
- runs interaction checks: drag and drop of prompt blocks, editing a block's
  name, sampling per provider, chat scrolling while a reply streams, the
  message editor's size, markdown rendering, the model picker, (i) dialogs,
  personas.

Needs: Python 3.10+, `pip install playwright`, `python -m playwright install chromium`,
and for building: cargo and trunk.

    python tools/browser/check.py [--no-build] [--only NAME,...] [--size desktop|phone] [-j N] [--headed]

Pages and checks run in parallel workers (-j per size), each with its own
shima and data; each worker's output is in the output directory. How long
each took is kept in target/browser-check-times.json to share them out
evenly next time.

Exits non-zero if anything failed; the screenshots are kept either way.
"""

import argparse
import contextlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import traceback
import urllib.error
import urllib.request
import zlib
from pathlib import Path

from playwright.sync_api import Locator, sync_playwright

ROOT = Path(__file__).resolve().parents[2]
PORT = 18450
MOCK_PORT = 18451
BASE = f"http://127.0.0.1:{PORT}"
# Narrower than this, a page opened beside a chat covers it instead (the
# stylesheet's .side-panel media query).
ONE_COLUMN = 800
PHONE_BAR = 600  # narrower: the sidebar is a drawer (style.css)
USER = {"username": "tester", "password": "correct horse battery"}

DESKTOP = {"viewport": {"width": 1280, "height": 800}}
PHONE = {"viewport": {"width": 390, "height": 844}, "is_mobile": True, "has_touch": True, "device_scale_factor": 2}

# The greeting doubles as the markdown test: everything a message may contain.
GREETING = """*Aki looks up.* "You're late," she says. "Again."

## A heading

Some **bold**, *italic*, ~~struck~~, `code`, <mark>marked</mark>, H<sub>2</sub>O, x<sup>2</sup>,
<kbd>Ctrl</kbd>+<kbd>C</kbd>, <u>underlined</u>, <small>small print</small> and <ins>inserted</ins>.

> A quote block with "quoted speech" inside.
>
> > And a quote inside it. :fire: at 10:30:00

| Road | Length |
|------|--------|
| Mountain pass | short |
| River road | long |

- [x] packed
- [ ] slept

```rust
fn main() {
    let road = "river"; // the long way
    println!("{road}");
}
```
| Right after | the code |
|---|---|
| a | table |

<details><summary>A secret</summary>Hidden text.</details>

<script>window.__pwned = true</script><img src=x onerror="window.__pwned = true">
<span style="color:red" onclick="window.__pwned = true">styled span</span>

"""

LONG_NOTES = """# About Aki

A **fox spirit** who runs a tea house. Best with a slow-burn story.

- Likes: rain, "proper" tea, riddles
- Dislikes: hurry
"""


class Failures:
    def __init__(self):
        self.items = []

    def add(self, where, what):
        self.items.append(f"{where}: {what}")
        print(f"  FAIL {what}")

    def check(self, where, ok, what):
        if ok:
            print(f"  ok   {what}")
        else:
            self.add(where, what)
        return ok


# ---------------------------------------------------------------- setup

def png(width, height, rgb):
    """A plain-colored PNG, for avatars."""
    row = b"\x00" + bytes(rgb) * width
    raw = zlib.compress(row * height)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", raw) + chunk(b"IEND", b"")


class Api:
    def __init__(self):
        self.cookie = None

    def call(self, method, path, body=None, raw=None, ctype="application/json"):
        data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
        req = urllib.request.Request(BASE + path, data=data, method=method)
        if data is not None:
            req.add_header("content-type", ctype)
        if self.cookie:
            req.add_header("cookie", self.cookie)
        try:
            with urllib.request.urlopen(req) as r:
                if r.headers.get("set-cookie"):
                    self.cookie = r.headers["set-cookie"].split(";")[0]
                out = r.read()
                return json.loads(out) if out and "json" in r.headers.get("content-type", "") else out
        except urllib.error.HTTPError as e:
            raise RuntimeError(f"{method} {path}: {e.code} {e.read()[:300]!r}") from None


def seed(api):
    api.call("POST", "/api/auth/setup", USER)
    conn = api.call("POST", "/api/connections", {
        "name": "Mock", "provider": "custom", "model": "mock-large",
        "base_url": f"http://127.0.0.1:{MOCK_PORT}/v1",
    })
    key = api.call("POST", "/api/keys", {"name": "Anthropic", "value": "sk-ant-api03-test-0123456789abcd"})
    api.call("POST", "/api/connections", {"name": "Claude", "provider": "anthropic", "model": "claude-opus-5-5",
                                         "key_id": key["id"]})

    aki = api.call("POST", "/api/characters", {
        "name": "Aki", "description": "{{char}} is a fox spirit who runs a tea house in the mountains.",
        "personality": "Teasing, patient.", "scenario": "A rainy evening.",
        "first_mes": GREETING, "creator_notes": LONG_NOTES, "tags": ["fox", "slow burn"],
    })
    aid = aki["summary"]["id"]
    api.call("PUT", f"/api/characters/{aid}/avatar", raw=png(64, 64, (200, 120, 60)), ctype="image/png")
    api.call("POST", "/api/characters", {
        "name": "Brannoch the Exceedingly Long-Named Wanderer of the Northern Wastes",
        "description": "Long name, no avatar.", "first_mes": "Hm.",
    })

    many_keys = [f"keyword{i}" for i in range(40)] + ["/drag(on|ons)\\b/i", "a rather long keyword phrase"]
    api.call("POST", "/api/lorebooks", {"name": "World", "description": "Places and people.", "entries": [
        {"keys": many_keys, "secondary_keys": ["night", "storm"], "content": "Lots of keys. " * 30,
         "name": "An entry with very many keywords and a long name that goes on"},
        {"keys": ["castle"], "content": "@@depth 2\nThe castle is cold.", "constant": True},
        {"keys": ["tea"], "content": "Aki's tea is famous.", "position": "after_char"},
    ]})
    api.call("PUT", f"/api/characters/{aid}/lorebook", {"entries": [{"keys": ["tail"], "content": "{{char}} has nine tails."}]})
    examples = ROOT / "examples"
    willow = api.call("POST", "/api/lorebooks/import?filename=willowmere.lorebook.json",
                      raw=(examples / "lorebooks" / "willowmere.lorebook.json").read_bytes())
    api.call("POST", "/api/lorebooks/import?filename=old-magic.lorebook.json",
             raw=(examples / "lorebooks" / "old-magic.lorebook.json").read_bytes())
    world = next(b["id"] for b in api.call("GET", "/api/lorebooks") if b["name"] == "World")
    # Aki uses World; Willowmere is global (below); Old magic is unused.
    api.call("PUT", f"/api/characters/{aid}/lorebooks", [world])

    preset = api.call("GET", "/api/presets")[0]
    preset["blocks"].insert(1, {"id": "00000000-0000-0000-0000-0000000000a1", "name": "Style guide", "kind": "custom",
                                "content": "Write vividly.", "role": "system"})
    preset["blocks"].append({"id": "00000000-0000-0000-0000-0000000000a2", "name": "Author's note", "kind": "custom",
                             "content": "Keep it short.", "role": "system", "depth": 4})
    preset["blocks"].append({"id": "00000000-0000-0000-0000-0000000000a3", "name": "Last reminder", "kind": "custom",
                             "content": "Stay in character.", "role": "system", "depth": 0})
    api.call("PUT", f"/api/presets/{preset['id']}", preset)

    api.call("PUT", "/api/settings", {
        "connection_id": conn["id"],
        "personas": [
            {"id": "00000000-0000-0000-0000-0000000000b1", "name": "Mo", "description": "A traveler with a map."},
            {"id": "00000000-0000-0000-0000-0000000000b2", "name": "Sir Reginald", "description": "A knight."},
        ],
        "persona_id": "00000000-0000-0000-0000-0000000000b1",
        "lorebook_ids": [willow["id"]],
    })
    api.call("PUT", "/api/personas/00000000-0000-0000-0000-0000000000b1/avatar",
             raw=png(64, 64, (60, 120, 200)), ctype="image/png")
    chat = api.call("POST", "/api/chats", {"characters": [aid]})
    return {"aki": aid, "chat": chat["id"], "preset": preset["id"], "world": world, "willowmere": willow["id"]}


def wait_for_server(proc):
    for _ in range(120):
        if proc.poll() is not None:
            raise RuntimeError("shima exited at startup")
        try:
            urllib.request.urlopen(BASE + "/api/auth/status", timeout=1)
            return
        except Exception:
            time.sleep(0.25)
    raise RuntimeError("shima didn't start")


# ---------------------------------------------------------------- page helpers

LAYOUT_JS = r"""
() => {
  const issues = new Set();
  const desc = el => {
    let s = el.tagName.toLowerCase();
    if (typeof el.className === 'string' && el.className.trim()) s += '.' + el.className.trim().split(/\s+/).join('.');
    const text = (el.innerText || el.value || '').trim().slice(0, 30);
    return text ? `${s} "${text}"` : s;
  };
  const vw = document.documentElement.clientWidth;
  for (const scroller of document.querySelectorAll('.page, .messages')) {
    if (scroller.scrollWidth > scroller.clientWidth + 1)
      issues.add(`${desc(scroller).split(' ')[0]} scrolls sideways (${scroller.scrollWidth} > ${scroller.clientWidth})`);
  }
  // Not seen: closed, a drag's ghost, or invisible (a phone's closed drawer).
  const hidden = el => el.closest('.drag-ghost, .modal-backdrop, details:not([open]) > :not(summary)')
    || getComputedStyle(el).visibility === 'hidden';
  // The part of an element that can be seen: ancestors that clip
  // (an ellipsis, a scroller) cut it down.
  const visible = el => {
    const r = el.getBoundingClientRect();
    let left = r.left, right = r.right;
    for (let a = el.parentElement; a && a !== document.body; a = a.parentElement) {
      if (getComputedStyle(a).overflowX === 'visible') continue;
      const ar = a.getBoundingClientRect();
      left = Math.max(left, ar.left);
      right = Math.min(right, ar.right);
    }
    return { left, right, width: right - left, height: r.height };
  };
  for (const el of document.querySelectorAll('.app *')) {
    if (hidden(el)) continue;
    const r = visible(el);
    if (r.width <= 0 || r.height === 0) continue;
    if (r.right > vw + 1 || r.left < -1) issues.add(`${desc(el)} sticks out of the screen by ${Math.round(Math.max(r.right - vw, -r.left))}px`);
  }
  // Content wider than its box (and not scrolled or clipped) spills over neighbors.
  for (const el of document.querySelectorAll('.app *')) {
    if (hidden(el) || el.clientWidth === 0) continue;
    const cs = getComputedStyle(el);
    if (cs.display === 'inline' || cs.overflowX !== 'visible') continue;
    if (['svg', 'path', 'select', 'input', 'textarea'].includes(el.tagName.toLowerCase())) continue;
    if (el.scrollWidth > el.clientWidth + 2) issues.add(`${desc(el)} overflows its box by ${el.scrollWidth - el.clientWidth}px`);
  }
  // Text cut to an ellipsis is fine; cut to a letter or two, it's unreadable.
  for (const el of document.querySelectorAll('.app *')) {
    if (hidden(el) || el.clientWidth === 0) continue;
    const cs = getComputedStyle(el);
    if (cs.textOverflow !== 'ellipsis' || el.scrollWidth <= el.clientWidth + 1) continue;
    if (el.clientWidth < parseFloat(cs.fontSize) * 3) issues.add(`${desc(el)} is squeezed to ${el.clientWidth}px`);
  }
  for (const b of document.querySelectorAll('button.icon, a.icon')) {
    if (hidden(b)) continue;
    const r = b.getBoundingClientRect();
    if (r.width && Math.abs(r.width - r.height) > 1) issues.add(`${desc(b)} isn't square (${r.width}x${r.height})`);
  }
  // Fields side by side: their inputs must line up.
  const controlOf = f => f.querySelector(':scope > input, :scope > select, :scope > textarea, :scope > .combobox, :scope > .row > input');
  for (const box of document.querySelectorAll('.fields, .row')) {
    const fields = [...box.children].filter(c => c.matches('label:not(.inline), .field') && controlOf(c));
    const rows = new Map();
    for (const f of fields) {
      const top = Math.round(f.getBoundingClientRect().top);
      const key = [...rows.keys()].find(k => Math.abs(k - top) < 4) ?? top;
      rows.set(key, [...(rows.get(key) || []), f]);
    }
    for (const row of rows.values()) {
      if (row.length < 2) continue;
      const tops = row.map(f => controlOf(f).getBoundingClientRect().top);
      if (Math.max(...tops) - Math.min(...tops) > 1)
        issues.add(`fields don't line up: ${row.map(f => desc(f).split('"')[1] || '?').join(' / ')} (${tops.map(Math.round).join(', ')})`);
    }
  }
  return [...issues].slice(0, 25);
}
"""

# Let the page grow to its full length, for a whole-page screenshot.
UNCLIP_CSS = ".app{position:static!important;height:auto!important;min-height:100vh} .page{overflow:visible!important;flex:none!important}"


def still(page):
    """Wait for what's moving (style.css's motion) to come to rest; what
    moves for good (a spinner) is left out."""
    page.evaluate("""() => Promise.race([
        Promise.all(document.getAnimations()
            .filter(a => a.effect?.getComputedTiming().endTime !== Infinity)
            .map(a => a.finished.catch(() => {}))),
        new Promise(r => setTimeout(r, 2000)),
    ])""")



# Where something is, once it has come to rest.
_bounding_box = Locator.bounding_box
Locator.bounding_box = lambda self, *a, **k: (still(self.page), _bounding_box(self, *a, **k))[1]


class Session:
    def __init__(self, browser, name, opts, out, failures):
        self.name, self.out, self.failures = name, out, failures
        self.context = browser.new_context(base_url=BASE, **opts)
        self.context.set_default_timeout(6000)
        self.page = self.context.new_page()
        self.errors = []
        self.page.on("console", lambda m: m.type == "error" and self.errors.append(f"console: {m.text}"))
        self.page.on("pageerror", lambda e: self.errors.append(f"exception: {e}"))
        # The app asks with its own dialogs (dialog.rs), never the browser's.
        self.page.on("dialog", lambda d: (self.errors.append(f"browser dialog: {d.message}"), d.dismiss()))
        # Leaving a page cancels its requests in flight: that's not a failure.
        self.leaving = False
        self.page.on("requestfailed", lambda r: None if self.leaving and "ERR_ABORTED" in (r.failure or "")
                     else self.errors.append(f"request failed: {r.url} {r.failure}"))
        r = self.context.request.post("/api/auth/login", data=USER)
        assert r.ok, r.text()

    def where(self, what):
        return f"[{self.name}] {what}"

    def goto(self, path, ready=".page-head, .chat-head"):
        self.errors.clear()
        self.leaving = True
        try:
            self.page.goto(path)
        finally:
            self.leaving = False
        self.page.wait_for_selector(ready, timeout=10_000)
        self.settle()

    def settle(self, ms=400):
        try:
            self.page.wait_for_load_state("networkidle", timeout=3000)
        except Exception:
            pass
        self.page.wait_for_timeout(ms)

    def shot(self, label, whole=True):
        path = self.out / f"{self.name}-{label}.png"
        still(self.page)
        if whole:
            style = self.page.add_style_tag(content=UNCLIP_CSS)
            self.page.wait_for_timeout(50)
            self.page.screenshot(path=path, full_page=True)
            style.evaluate("s => s.remove()")
        else:
            self.page.screenshot(path=path)
        return path

    def layout(self, label):
        still(self.page)
        issues = self.page.evaluate(LAYOUT_JS)
        self.failures.check(self.where(label), not issues, f"{label}: layout" + ("" if not issues else ":\n      " + "\n      ".join(issues)))

    def no_errors(self, label):
        errors = [e for e in self.errors if "favicon" not in e]
        self.failures.check(self.where(label), not errors, f"{label}: no console errors" + ("" if not errors else ":\n      " + "\n      ".join(errors[:10])))
        self.errors.clear()

    def page_pass(self, label, path, ready=".page-head, .chat-head", before_shot=None):
        print(f"- {self.name} {label}")
        self.goto(path, ready)
        if before_shot:
            before_shot(self.page)
            self.settle(200)
        self.shot(label)
        self.layout(label)
        self.no_errors(label)


# ---------------------------------------------------------------- interaction checks

def check_markdown(s, ids):
    print(f"- {s.name} markdown")
    s.goto(f"/chat/{ids['chat']}")
    msg = s.page.locator("article.msg").first
    f, w = s.failures, s.where("markdown")
    for tag in ["mark", "sub", "sup", "kbd", "u", "small", "ins", "del", "h2", "table", "blockquote", "details", "summary"]:
        f.check(w, msg.locator(tag).count() > 0, f"<{tag}> rendered")
    f.check(w, msg.locator(".quote").count() >= 2, "quoted speech colored")
    text = msg.inner_text()
    f.check(w, "🔥" in text and ":fire:" not in text and "10:30:00" in text, "emoji shortcodes (and only those)")
    look = msg.evaluate("""m => {
        const css = e => getComputedStyle(e);
        const outer = m.querySelector('blockquote'), inner = outer.querySelector('blockquote');
        const code = [...m.querySelectorAll('code')].find(c => !c.closest('.codeblock'));
        const cb = m.querySelector('.codeblock'), next = cb.nextElementSibling;
        return {
          quoteBg: css(outer).backgroundColor, innerBg: css(inner).backgroundColor,
          quoteColor: css(outer).color, textColor: css(m.querySelector('.text')).color,
          codeBorder: css(code).borderTopStyle,
          gap: next.getBoundingClientRect().top - cb.getBoundingClientRect().bottom, nextTag: next.tagName,
        };
    }""")
    f.check(w, look["quoteBg"] not in ("rgba(0, 0, 0, 0)", "transparent") and look["innerBg"] == look["quoteBg"],
            f"quotes are tinted, translucent so nesting deepens ({look['quoteBg']})")
    f.check(w, look["quoteColor"] == look["textColor"], "quotes keep the text color")
    f.check(w, look["codeBorder"] == "solid", "inline code has an outline")
    f.check(w, look["nextTag"] == "TABLE" and look["gap"] >= 6, f"space between a code block and a table ({look['gap']}px)")
    f.check(w, msg.locator(".codeblock .hl-kw").count() > 0, "code block highlighted")
    # Long lines wrap at a space; a word longer than the block is broken; indentation stays.
    wrap = msg.evaluate("""m => {
        const pre = m.querySelector('.codeblock pre'), code = pre.querySelector('code'), was = code.innerHTML;
        const rects = (from, to) => {
            const r = document.createRange();
            r.setStart(code.firstChild, from); r.setEnd(code.firstChild, to);
            return [...r.getClientRects()].filter(b => b.width > 0);
        };
        const words = '    ' + 'some words '.repeat(40), long = 'x'.repeat(400);
        code.textContent = words + '\\n' + long;
        const split = [...words.matchAll(/\\w+/g)].filter(w => rects(w.index, w.index + w[0].length).length > 1).length;
        const box = code.getBoundingClientRect(), start = words.length + 1;
        const out = {
            over: pre.scrollWidth - pre.clientWidth, split, indent: rects(4, 5)[0].left - box.left,
            words: new Set(rects(0, words.length).map(b => b.top)).size, long: rects(start, start + 400).length,
        };
        code.innerHTML = was;
        return out;
    }""")
    f.check(w, wrap["over"] <= 0 and wrap["words"] > 1 and wrap["long"] > 1 and wrap["split"] == 0 and wrap["indent"] > 10,
            f"long lines in a code block wrap, between words where they can ({wrap})")
    f.check(w, msg.locator("input[type=checkbox][disabled]").count() == 2, "task list checkboxes")
    off = msg.evaluate("""m => [...m.querySelectorAll('li > input[type=checkbox]')].map(c => {
        const li = c.parentElement, range = document.createRange();
        range.selectNodeContents(li);
        const line = [...range.getClientRects()].find(r => r.width > 2 && r.left > c.getBoundingClientRect().right);
        const cb = c.getBoundingClientRect();
        return line ? Math.abs((cb.top + cb.bottom) / 2 - (line.top + line.bottom) / 2) : 99;
    })""")
    f.check(w, off and max(off) <= 3, f"task checkboxes are centered on their line ({off})")
    f.check(w, msg.evaluate("m => getComputedStyle(m.querySelector('li:has(> input[type=checkbox])')).listStyleType") == "none",
            "task items have no bullet")
    f.check(w, not s.page.evaluate("window.__pwned === true"), "scripts and event handlers don't run")
    f.check(w, msg.locator(".text :is(script, img, [onclick])").count() == 0, "unsafe tags and attributes removed")
    f.check(w, msg.locator("span[style]", has_text="styled span").count() == 1, "inline styles kept")
    notes = s.page.locator(".creator-notes")
    f.check(w, notes.count() == 1 and notes.locator("h1").count() == 1, "creator's notes shown as markdown")
    # Copy button on code blocks.
    s.context.grant_permissions(["clipboard-read", "clipboard-write"])
    btn = msg.locator(".copy-code").first
    btn.click()
    f.check(w, "Copied" in btn.inner_text(), "copy button reacts")
    s.no_errors("markdown")


HTML_MESSAGE = """<style>
.glow { color: rgb(1, 2, 3); }
body, .chat-head { display: none; }
.pin { position: fixed; top: 0; left: 0; width: 100vw; height: 100vh; }
</style>
<p class="glow">Glowing.</p>
<div class="pin">pinned</div>
<thinking>Thoughts shown, tags not.</thinking>
<a href="https://example.com">a link</a>
"""


def check_message_html(s, ids):
    """HTML in a message: its <style> reaches message text and nothing else,
    with its classes; what it positions stays inside it."""
    print(f"- {s.name} message html")
    page, f, w = s.page, s.failures, s.where("message html")
    chat = s.context.request.post("/api/chats", data={"characters": [ids["aki"]]}).json()["id"]
    s.goto(f"/chat/{chat}")
    page.locator(".composer textarea").fill(HTML_MESSAGE)
    send_menu(page, "Post")
    msg = page.locator("article.msg").last
    msg.locator(".custom-glow").wait_for()
    f.check(w, msg.locator(".custom-glow").evaluate("e => getComputedStyle(e).color") == "rgb(1, 2, 3)",
            "a message's <style> styles its classes")
    f.check(w, page.locator(".chat-head").is_visible() and page.evaluate("getComputedStyle(document.body).display") != "none",
            "...and nothing outside message text")
    pin, text = msg.locator(".custom-pin").bounding_box(), msg.locator(".text").bounding_box()
    f.check(w, pin and text and abs(pin["x"] - text["x"]) <= 1 and pin["y"] >= text["y"] - 1,
            f"what it positions, even fixed, is placed inside it ({pin}, {text})")
    outside = msg.locator(".text").evaluate("""t => { const r = t.getBoundingClientRect();
        const e = document.elementFromPoint(r.left + 5, Math.max(r.top - 20, 1));
        return !!(e && e.closest('.custom-pin')); }""")
    f.check(w, not outside, "...and clipped to it")
    shown = msg.locator(".text").inner_text()
    f.check(w, "Thoughts shown, tags not." in shown and "<thinking>" not in shown, f"made-up tags are left out, what's in them shown ({shown!r})")
    f.check(w, msg.locator("a[href='https://example.com'][target=_blank]").count() == 1, "links open in a new tab")
    # A message with a bit of everything, also there to paste into a chat.
    sample = (ROOT / "examples" / "message-html.md").read_text(encoding="utf-8")
    page.locator(".composer textarea").fill(sample)
    send_menu(page, "Post")
    msg = page.locator("article.msg").last
    msg.locator(".custom-card").wait_for()
    text = msg.locator(".text:has(.custom-card)")
    text.locator("summary").click()
    shown = text.inner_text()
    f.check(w, not any(f"HIDDEN {n}" in shown for n in range(1, 6)) and "-->" not in shown.replace("<!-- shown -->", "").replace("as written -->", ""),
            "comments aren't shown, however many lines they take")
    f.check(w, "<!-- shown -->" in shown and "<!-- 10. Code" in shown and "<style>body" in shown, "...except in code")
    f.check(w, text.locator("center strong").count() == 1 and text.locator("summary strong").count() == 1
            and text.locator("details em").count() == 1 and text.locator("details li").count() == 2, "markdown works in <center> and <details>")
    f.check(w, text.locator("em", has_text="This line is italic.").count() == 1
            and text.locator("strong", has_text="This line is bold").count() == 1, "...and right after a block")
    f.check(w, text.locator(".custom-card .custom-bar").count() == 1 and text.locator(".codeblock").count() == 1,
            "indented HTML isn't code, and a tag may take several lines")
    f.check(w, "HP: 10\nMP: 5" in shown and "<status>" not in shown, "lines in made-up tags stay lines")
    f.check(w, text.locator("a[href='https://example.com/?a=1&b=2']").count() == 1, "&amp; in a link is read")
    msg.locator("b", has_text="clicking this").click()
    f.check(w, page.title() != "BROKEN", "scripts and handlers in it don't run")
    s.no_errors("message html")


def check_chat_scroll(s, ids):
    print(f"- {s.name} chat streaming")
    s.goto(f"/chat/{ids['chat']}")
    page, f, w = s.page, s.failures, s.where("chat")
    scroller = page.locator(".messages")
    gap = "e => e.scrollHeight - e.scrollTop - e.clientHeight"
    page.wait_for_selector("article.msg")
    page.wait_for_timeout(800)  # late layout: avatars, fonts
    f.check(w, scroller.evaluate(gap) <= 4, f"a chat opens at the bottom ({scroller.evaluate(gap)}px left)")
    # Also when opened from the list, inside the app.
    s.goto("/")
    page.locator("a[href^='/chat/%s']" % ids["chat"]).first.click()
    page.wait_for_selector("article.msg")
    page.wait_for_timeout(800)
    f.check(w, scroller.evaluate(gap) <= 4, f"and when opened from the chat list ({scroller.evaluate(gap)}px left)")
    before = page.locator("article.msg").count()
    box = page.locator(".composer textarea")
    box.fill("Hello there. Which road should we take?")
    page.locator(".composer button[type=submit]").click()
    page.wait_for_selector(".msg.streaming", timeout=5000)
    page.wait_for_timeout(900)  # the one smooth scroll to the reply
    yours, reply, room = page.evaluate("""() => {
        const s = document.querySelector('.messages');
        const top = e => e.getBoundingClientRect().top - s.getBoundingClientRect().top;
        return [top([...document.querySelectorAll('article.msg.user')].pop()),
                top(document.querySelector('.msg.streaming')), s.clientHeight]; }""")
    # Your message above it at the top, unless that leaves the reply less
    # than 60% of the view: then only your message's end shows.
    f.check(w, -4 <= yours <= 16 or (yours < -4 and abs(reply - room * 0.4) <= 12),
            f"the new reply is shown under your message, at the top of the list (yours at {yours:.0f}px, the reply at {reply:.0f}px of {room}px)")
    tops = []
    for _ in range(12):
        tops.append(scroller.evaluate("e => e.scrollTop"))
        page.wait_for_timeout(120)
    f.check(w, max(tops) - min(tops) <= 2, f"streaming doesn't scroll the list ({min(tops)}..{max(tops)})")
    # The user can scroll while it streams, and it stays where they put it.
    scroller.evaluate("e => e.scrollBy(0, -150)")
    page.wait_for_timeout(100)
    held = scroller.evaluate("e => e.scrollTop")
    page.wait_for_timeout(500)
    f.check(w, abs(scroller.evaluate("e => e.scrollTop") - held) <= 2, "scrolling during the stream isn't undone")
    s.shot("chat-streaming", whole=False)
    page.wait_for_selector(".composer button[type=submit]", timeout=20_000)
    page.wait_for_timeout(300)
    after = scroller.evaluate("e => e.scrollTop")
    f.check(w, abs(after - held) <= 2, f"the finished reply doesn't move the list ({held} -> {after})")
    f.check(w, page.locator("article.msg").count() == before + 2 and page.locator(".msg.streaming").count() == 0,
            "the reply is committed in place")
    s.shot("chat-done", whole=False)
    s.no_errors("chat streaming")


# Where an element is on screen (its top, from the top of the message list),
# and the list's scroll position, in each frame as it's painted. `sel` finds
# the element anew each time (it may be built again).
#
# Read by an IntersectionObserver made anew for each frame: the browser takes
# its positions once everything that runs before a paint has (animation
# frames, layout, resize observers). A task posted from the animation frame
# won't do: the next piece of a reply can come in before it runs, and it'd
# see the list with that in but not yet put right, which is never painted.
RECORD_JS = """sel => {
  const rec = window.__rec = []; window.__recOn = true;
  const s = document.querySelector('.messages'), content = s.firstElementChild;
  const frame = () => {
    const el = document.querySelector(sel);
    const h = document.querySelector('.msg.streaming')?.offsetHeight ?? 0;
    const seen = new IntersectionObserver(entries => {
      seen.disconnect();
      const at = target => entries.find(e => e.target === target);
      const list = at(content), it = at(el), top = list.rootBounds.top;
      // No size: it was taken out before the paint.
      rec.push({t: list.time, h, top: top - list.boundingClientRect.top,
        y: it?.boundingClientRect.width ? it.boundingClientRect.top - top : null});
    }, {root: s});
    seen.observe(content);
    if (el && el !== s) seen.observe(el);
    // Not once another recording has begun.
    if (window.__recOn && window.__rec === rec) requestAnimationFrame(frame);
  };
  requestAnimationFrame(frame);
}"""


def recorded(page):
    page.evaluate("window.__recOn = false")
    # Under load the observers can report out of order.
    return sorted(page.evaluate("window.__rec"), key=lambda r: r["t"])


def jumps(rec, key="y", since=0, tolerance=1.5):
    """The frames (after `since` ms) where `key` moved from the frame before
    (or a note that it was never seen)."""
    rec = [r for r in rec if r["t"] >= since and r[key] is not None]
    if len(rec) < 10:
        return [("only seen in", len(rec), "frames")]
    return [(b["t"], round(a[key]), round(b[key])) for a, b in zip(rec, rec[1:]) if abs(b[key] - a[key]) > tolerance]


def check_stream_steady(s, ids):
    """A reply a display regex shortens as it streams (a block it hides,
    once closed), and new swipes of it: nothing on screen moves that you
    didn't move."""
    print(f"- {s.name} steady streaming")
    page, f, w = s.page, s.failures, s.where("steady streaming")
    api = s.context.request
    vee = api.post("/api/characters", data={"name": "Vee", "first_mes": "Hello."}).json()["summary"]["id"]
    rid = api.post("/api/regexes/import", data={"scriptName": "Hide blocks", "findRegex": "/\\[hide\\][\\s\\S]*?\\[\\/hide\\]/g",
                                                "replaceString": "", "placement": [2], "markdownOnly": True}).json()[0]["id"]
    api.put(f"/api/characters/{vee}/regexes", data=[{"id": rid}])
    chat = api.post("/api/chats", data={"characters": [vee]}).json()["id"]
    s.goto(f"/chat/{chat}")
    scroller = page.locator(".messages")
    # Some messages before, so there's room to scroll.
    for i in range(6):
        page.locator(".composer textarea").fill(f"Message {i}. " + "Words go on. " * 30)
        send_menu(page, "Post")
        page.wait_for_function("n => document.querySelectorAll('article.msg').length >= n", arg=i + 2)
    page.wait_for_timeout(300)

    # The reply where it was put, untouched: what's above it stays still as
    # the reply grows, shrinks, grows again, and is saved.
    count = page.locator("article.msg").count()
    page.locator(".composer textarea").fill("Please do the regex test.")
    page.locator(".composer button[type=submit]").click()
    page.wait_for_function("n => document.querySelectorAll('article.msg:not(.streaming)').length === n", arg=count + 1)
    yours = page.locator("article.msg.user").last.get_attribute("data-msg")
    page.evaluate(RECORD_JS, f"[data-msg='{yours}']")
    page.wait_for_selector(".msg.streaming", timeout=5000)
    page.wait_for_timeout(1000)  # the one smooth scroll to the reply
    settled = page.evaluate("performance.now()")
    page.wait_for_function("!document.querySelector('.msg.streaming')", timeout=30_000)
    page.wait_for_timeout(600)
    rec = recorded(page)
    moved = jumps(rec, since=settled)
    f.check(w, not moved, f"left alone, the list doesn't move while the reply grows, shrinks and is saved ({moved[:6]})")

    # The block going away while the list still slides to the reply: the
    # slide goes on, one way, to where it was going.
    for ms in (60, 120, 200, 300, 450):
        count = page.locator("article.msg").count()
        page.locator(".composer textarea").fill(f"Now the regex slide {ms}.")
        # Your message, from the frame it's first in.
        page.evaluate(RECORD_JS, f"article.msg:nth-child({count + 1} of article.msg)")
        page.locator(".composer button[type=submit]").click()
        if ms in (200, 450):
            # Writing the next message meanwhile doesn't stop it either.
            page.wait_for_selector(".msg.streaming", timeout=5000)
            page.locator(".composer textarea").press_sequentially("and so on and on ", delay=25)
        page.wait_for_function("n => document.querySelectorAll('article.msg:not(.streaming)').length === n", arg=count + 2, timeout=30_000)
        page.wait_for_timeout(800)
        rec = recorded(page)
        ys = [round(r["y"], 1) for r in rec if r["y"] is not None]
        f.check(w, any(a["h"] > b["h"] + 100 > 100 for a, b in zip(rec, rec[1:])), f"(the reply did shrink, {ms}ms in)")
        back = [(a, b) for a, b in zip(ys, ys[1:]) if b > a + 1]
        f.check(w, len(ys) > 10 and not back and -4 <= ys[-1] <= 16,
                f"a reply shrinking {ms}ms into the slide to it doesn't disturb it (back: {back[:6]}, from {ys[:1]} to {ys[-1:]})")

    # Scrolled down to its end while it streams: the block going away
    # doesn't pull the list up.
    count = page.locator("article.msg").count()
    page.locator(".composer textarea").fill("Another regex test, please.")
    page.locator(".composer button[type=submit]").click()
    page.wait_for_function("n => document.querySelectorAll('article.msg:not(.streaming)').length === n", arg=count + 1)
    page.wait_for_selector(".msg.streaming", timeout=5000)
    page.wait_for_function("() => document.querySelector('.msg.streaming')?.innerText.includes('Hidden line 20')", timeout=10_000)
    page.wait_for_timeout(300)
    scroller.evaluate("e => e.scrollTo(0, e.scrollHeight - e.clientHeight)")
    page.wait_for_timeout(100)
    page.evaluate(RECORD_JS, ".messages")
    page.wait_for_function("!document.querySelector('.msg.streaming')", timeout=30_000)
    page.wait_for_timeout(600)
    rec = recorded(page)
    moved = jumps(rec, key="top")
    f.check(w, not moved, f"scrolled down while it streams, the list stays where it was put ({moved[:6]})")

    # A new swipe: the message stays where it is, from asking to saved.
    scroller.evaluate("e => e.scrollTo(0, e.scrollHeight - e.clientHeight)")
    page.wait_for_timeout(300)
    last = page.locator("article.msg").last
    mid = last.get_attribute("data-msg")
    last.evaluate("m => { const s = m.closest('.messages'); s.scrollTop = m.offsetTop - 40 }")
    page.wait_for_timeout(300)
    page.evaluate(RECORD_JS, f"[data-msg='{mid}']")
    page.evaluate("document.activeElement.blur()")
    page.evaluate("""mid => { window.__slid = false; const seen = () => {
        const el = document.querySelector(`[data-msg='${mid}'] .msg-content`);
        if (el?.getAnimations().some(a => a.animationName === 'from-right' && a.playState === 'running')) window.__slid = true;
        else if (!window.__slid) requestAnimationFrame(seen); }; requestAnimationFrame(seen); }""", mid)
    page.keyboard.press("Control+ArrowRight")
    page.wait_for_selector(".composer button.danger", timeout=8000)
    page.wait_for_timeout(600)
    slid = page.evaluate("window.__slid")
    page.wait_for_selector(".composer button[type=submit]", timeout=30_000)
    page.wait_for_timeout(600)
    rec = recorded(page)
    moved = jumps(rec)
    f.check(w, not moved, f"a new swipe doesn't move its message, from asking to saved ({moved[:6]})")
    f.check(w, slid, "the new swipe slides in, empty while it's on its way")
    s.no_errors("steady streaming")


def check_send(s, ids):
    """Sending: the message box is back to its size at once, and the message
    is in view, wherever in the chat you were."""
    print(f"- {s.name} sending")
    page, f, w = s.page, s.failures, s.where("sending")
    api = s.context.request
    wren = api.post("/api/characters", data={"name": "Tarn", "first_mes": "Hello.\n\n" * 40}).json()["summary"]["id"]
    chat = api.post("/api/chats", data={"characters": [wren]}).json()["id"]
    s.goto(f"/chat/{chat}")
    page.wait_for_selector("article.msg")
    page.wait_for_timeout(500)
    box, scroller = page.locator(".composer textarea"), page.locator(".messages")
    height = "e => e.offsetHeight"
    empty = box.evaluate(height)
    in_view = """() => { const m = [...document.querySelectorAll('article.msg.user')].pop()?.getBoundingClientRect(),
        l = document.querySelector('.messages').getBoundingClientRect();
        return !!m && m.top >= l.top - 1 && m.bottom <= l.bottom + 1; }"""
    for n, how in enumerate(("Post", "Send")):
        box.fill("One line\n" * 6 + "and the last.")
        tall = box.evaluate(height)
        f.check(w, tall > empty + 40, f"the message box grows with its text ({empty} -> {tall})")
        scroller.evaluate("e => e.scrollTo(0, 0)")
        page.wait_for_timeout(700)
        if how == "Post":
            send_menu(page, "Post")
        else:
            page.locator(".composer button[type=submit]").click()
        page.wait_for_function("n => document.querySelectorAll('article.msg.user').length === n", arg=n + 1)
        page.evaluate("() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))")
        f.check(w, box.evaluate(height) == empty, f"{how}: the box is back to its size ({empty}, now {box.evaluate(height)})")
        f.check(w, page.evaluate(in_view), f"{how}: from the top of the chat, the message is in view at once")
    page.wait_for_function("() => document.querySelectorAll('article.msg:not(.streaming)').length === 4", timeout=20_000)
    s.no_errors("sending")


def check_typing_at_bottom(s, ids):
    """At the bottom of a chat, typing keeps it there: as the message box
    grows, at its tallest, and as it gets smaller again. Also after a reply,
    whose place the list keeps."""
    print(f"- {s.name} typing at the bottom")
    page, f, w = s.page, s.failures, s.where("typing")
    api = s.context.request
    wren = api.post("/api/characters", data={"name": "Sorrel", "first_mes": "Hello.\n\n" * 40}).json()["summary"]["id"]
    chat = api.post("/api/chats", data={"characters": [wren]}).json()["id"]
    s.goto(f"/chat/{chat}")
    page.wait_for_selector("article.msg")
    page.wait_for_timeout(500)
    box, scroller = page.locator(".composer textarea"), page.locator(".messages")
    gap = "e => e.scrollHeight - e.scrollTop - e.clientHeight"
    frame = "() => new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r)))"

    def type_lines(when):
        scroller.evaluate("e => e.scrollTo(0, e.scrollHeight)")
        page.wait_for_timeout(700)
        box.click()
        small, off = box.evaluate("e => e.offsetHeight"), []
        began = scroller.evaluate("e => e.scrollTop")
        for key in [k for n in range(14) for k in ("Shift+Enter", "a", "b")] + ["Backspace"] * 42:
            page.keyboard.press(key)
            page.evaluate(frame)
            left = scroller.evaluate(gap)
            if left > 1.5:
                off.append((box.evaluate("e => e.offsetHeight"), key, round(left)))
        f.check(w, not off, f"{when}: typing keeps the chat at the bottom (box from {small}px; off: {off[:12]})")
        ended = scroller.evaluate("e => e.scrollTop")
        f.check(w, abs(ended - began) <= 1, f"{when}: with the box empty again the chat is where it was ({began} -> {ended})")

    type_lines("just opened")
    send(page, "A question.")
    page.wait_for_timeout(900)
    type_lines("after a reply")
    # Scrolled up, it stays where it is instead.
    scroller.evaluate("e => e.scrollTo(0, 200)")
    page.wait_for_timeout(700)
    tops = []
    for key in ["Shift+Enter", "a"] * 10:
        page.keyboard.press(key)
        page.evaluate(frame)
        tops.append(scroller.evaluate("e => e.scrollTop"))
    f.check(w, max(tops) - min(tops) <= 1 and abs(tops[0] - 200) <= 1, f"scrolled up, typing doesn't move the chat ({min(tops)}..{max(tops)})")
    s.no_errors("typing at the bottom")


def check_message_editor(s, ids):
    print(f"- {s.name} message editor")
    s.goto(f"/chat/{ids['chat']}")
    page, f, w = s.page, s.failures, s.where("editor")
    vh = page.viewport_size["height"]
    first = page.locator("article.msg").first
    first.hover()
    first.locator("button[title=Edit]").click()
    area = page.locator("textarea.edit")
    area.wait_for()
    page.wait_for_timeout(200)
    rich = area.input_value()
    h, sh, top = area.evaluate("e => [e.clientHeight, e.scrollHeight, e.getBoundingClientRect().top]")
    f.check(w, h >= min(sh, vh * 0.5) - 4, f"a long message gets a tall editor ({h}px for {sh}px of text)")
    f.check(w, h <= vh * 0.75, f"...but it fits on screen ({h}px of {vh})")
    f.check(w, 0 <= top < vh, "the editor is in view")
    s.shot("message-editor", whole=False)
    page.locator("button", has_text="Cancel").click()
    # A short message gets a small editor that grows while typing. Its own
    # message: checks run in any order.
    send(page, "A short one.")
    last = page.locator("article.msg.user").last
    last.hover()
    last.locator("button[title=Edit]").click()
    area = page.locator("textarea.edit")
    small = area.evaluate("e => e.clientHeight")
    f.check(w, small < 160, f"a short message gets a small editor ({small}px)")
    area.press("End")
    area.type("\nmore\nlines\nhere\nand\nmore")
    grown = area.evaluate("e => e.clientHeight")
    f.check(w, grown > small, f"the editor grows while typing ({small} -> {grown}px)")
    page.locator("button", has_text="Cancel").click()
    page.wait_for_timeout(300)

    # Canceling an edit of the last message, scrolled to the bottom, leaves
    # the message where it was: nothing jumps under the pointer.
    scroller = page.locator(".messages")
    scroller.evaluate("e => e.scrollTo(0, e.scrollHeight)")
    page.wait_for_timeout(200)
    last = page.locator("article.msg").last
    last.hover()
    last.locator("button[title=Edit]").click()
    page.locator("textarea.edit").wait_for()
    page.wait_for_timeout(300)
    cancel = last.locator("button", has_text="Cancel")
    cancel.scroll_into_view_if_needed()  # as you'd have it before tapping it
    page.wait_for_timeout(100)
    before = last.bounding_box()["y"]
    cancel.click()
    page.wait_for_timeout(400)
    after = last.bounding_box()["y"]
    f.check(w, abs(after - before) <= 1, f"canceling leaves the last message in place ({before:.0f} -> {after:.0f})")

    # The same with a last message that renders taller than its editor (rich
    # markdown), its top in view, at the bottom of the chat: closing the
    # editor makes the list longer, and the view must not follow it down.
    page.locator(".composer textarea").fill(rich)
    send_menu(page, "Post")
    page.wait_for_timeout(600)
    last = page.locator("article.msg").last
    scroller.evaluate("e => e.scrollTo(0, e.scrollHeight)")
    page.wait_for_timeout(200)
    # Its header just in view (as far down as that allows).
    last.evaluate("m => { const s = m.closest('.messages'); s.scrollTop = Math.min(s.scrollTop, m.offsetTop - 8) }")
    page.wait_for_timeout(300)
    last.locator("header").hover()
    opened_at = last.bounding_box()["y"]
    last.locator("button[title=Edit]").click()
    page.locator("textarea.edit").wait_for()
    page.wait_for_timeout(400)
    f.check(w, abs(last.bounding_box()["y"] - opened_at) <= 1,
            f"opening the editor leaves the message in place ({opened_at:.0f} -> {last.bounding_box()['y']:.0f})")
    cancel = last.locator("button", has_text="Cancel")
    view = scroller.bounding_box()
    cb = cancel.bounding_box()
    shown = cb and view and view["y"] <= cb["y"] and cb["y"] + cb["height"] <= view["y"] + view["height"]
    editing_height = last.bounding_box()["height"]
    before = last.bounding_box()["y"]
    cancel.click()
    page.wait_for_timeout(400)
    after = last.bounding_box()["y"]
    taller = last.bounding_box()["height"] - editing_height
    f.check(w, shown and taller > 20, f"(the message is in view and renders taller than its editor: {shown}, +{taller:.0f}px)")
    f.check(w, abs(after - before) <= 1, f"...canceling leaves it in place too ({before:.0f} -> {after:.0f})")
    # Tidy up for the checks after this one.
    last.locator("header").hover()
    last.locator("button[aria-haspopup=menu]").click()
    page.locator(".action-menu [role=menuitem]", has_text="Delete message").click()
    answer(page)
    page.wait_for_timeout(400)
    s.no_errors("message editor")


def drag(page, handle, target_y, steps=12):
    handle.scroll_into_view_if_needed()
    box = handle.bounding_box()
    x, y = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2
    page.mouse.move(x, y)
    page.mouse.down()
    for i in range(1, steps + 1):
        page.mouse.move(x + 3, y + (target_y - y) * i / steps)
        page.wait_for_timeout(16)


def block_names(page, nested=False):
    sel = ".blocks.nested > li.block .block-name .clamp" if nested else ".preset-main > section > .blocks > li.block > .block-head .block-name .clamp"
    return [t.strip() for t in page.locator(sel).all_inner_texts()]


def check_preset_editor(s, ids):
    print(f"- {s.name} preset editor")
    s.goto(f"/presets/{ids['preset']}")
    page, f, w = s.page, s.failures, s.where("preset")
    # The chat to preview with shows its character's picture, the same one
    # as in the chats list.
    # Other checks make chats as this runs, so pick one with a picture.
    chats = s.context.request.get("/api/chats").json()
    with_pic = [c for c in chats if c["cast"][0].get("avatar")]
    page.locator("button[aria-label='Preview with']").click()
    page.locator(".search-pop li[role=option]", has_text=with_pic[0]["title"]).first.click()
    lead = page.locator("button[aria-label='Preview with'] .lead img")
    f.check(w, appears(lead) and "/api/characters/" in (lead.get_attribute("src") or ""),
            "the preview's chat shows its character's picture")
    f.check(w, (lead.get_attribute("src") or "").endswith(f"v={with_pic[0]['cast'][0]['avatar']}"),
            "chats carry their character's picture, so every list shows the same one")
    names = block_names(page)
    f.check(w, names[:2] == ["Main prompt", "Style guide"], f"blocks listed ({names[:3]})")
    f.check(w, block_names(page, nested=True) == ["Author's note", "Last reminder"], "depth blocks are inside the chat history")
    f.check(w, page.locator(".depth-bar").count() == 2, "bars between depth groups")
    std = page.locator("li.block.standard").first
    custom = page.locator("li.block.custom").first
    look = "e => { const s = getComputedStyle(e); return [s.backgroundColor, s.boxShadow].join() }"
    f.check(w, std.count() and custom.count() and std.evaluate(look) == custom.evaluate(look),
            "standard blocks aren't tinted")
    weight = lambda b: b.locator(":scope > .block-head .block-name").first.evaluate("e => getComputedStyle(e).fontWeight")
    f.check(w, weight(std) != weight(custom), "but their names look different from custom ones")
    hist = page.locator("li.block", has=page.locator(".blocks.nested")).first
    head = hist.locator(":scope > .block-head")
    f.check(w, head.locator("input[type=checkbox], button.block-name, button[title=Remove]").count() == 0,
            "the chat history can't be switched off, closed or removed")
    f.check(w, page.locator("text=The chat's messages go here").count() == 0, "...and has no explanation inside")
    std_count = page.locator("li.block.standard").count()
    f.check(w, page.locator("li.block.standard > .block-head .kind-pill .ico").count() == std_count,
            "standard blocks show their kind in a pill with an icon")
    f.check(w, page.locator("li.block.standard", has_text="Main prompt").first.locator(".tag.role-system").count() == 1,
            "system role pills are shown")
    gaps = page.evaluate("""() => [...document.querySelectorAll('li.block.custom .block-name')].map(b => {
        const name = b.querySelector('.clamp').getBoundingClientRect(), tag = b.querySelector('.tag');
        return tag ? tag.getBoundingClientRect().left - name.right : 0; })""")
    f.check(w, gaps and all(g <= 12 for g in gaps), f"the role pill follows a block's name, however short ({gaps})")
    clipped = page.evaluate("""() => [...document.querySelectorAll('.block-name .clamp')]
        .filter(e => e.scrollHeight > e.clientHeight + 1).map(e => e.textContent)""")
    f.check(w, not clipped, f"block names aren't cut off at the bottom ({clipped})")

    # Saving status, Revert and Checkpoint: on the left, also wrapped below
    # the name.
    bar, title = page.locator(".page-head .autosave").bounding_box(), page.locator(".page-head .page-title").bounding_box()
    wrapped = bar["y"] >= title["y"] + title["height"] - 1
    f.check(w, not wrapped or bar["x"] < title["x"], f"the saving status is on the left ({'wrapped' if wrapped else 'beside'}, {bar['x']:.0f})")

    # A block folds open smoothly to its full height (its text box fits its
    # text once shown): no jump at the end.
    heights = page.locator("li.block.standard", has_text="Main prompt").first.evaluate("""async li => {
        li.querySelector('.block-name').click();
        const out = [];
        for (let i = 0; i < 40; i++) {
            await new Promise(r => requestAnimationFrame(r));
            const fold = li.querySelector('.fold');
            if (!fold) continue;
            out.push([Math.round(fold.getBoundingClientRect().height), fold.style.height !== '']);
            if (!fold.style.height && out.length > 2) break;
        }
        li.querySelector('.block-name').click();
        return out;
    }""")
    moving = [h for h, m in heights if m]
    end = heights[-1][0] if heights else 0
    f.check(w, len(moving) > 3 and all(a <= b for a, b in zip(moving, moving[1:])) and end - moving[-1] <= 3,
            f"a block folds open to its full height, no jump at the end ({moving[-3:]} -> {end})")
    page.wait_for_timeout(300)

    # Rename a custom block, close it, reopen it: the new name stays.
    row = page.locator("li.block.custom", has_text="Style guide").first
    row.locator(".block-name").first.click()
    name = row.locator(".block-body input").first
    name.fill("Style guide 2")
    row.locator(".block-name").first.click()
    row = page.locator("li.block.custom", has_text="Style guide 2").first
    row.locator(".block-name").first.click()
    f.check(w, row.locator(".block-body input").first.input_value() == "Style guide 2", "a renamed block keeps its name when reopened")
    row.locator(".block-name").first.click()
    std_row = page.locator("li.block.standard", has_text="Main prompt").first
    std_row.locator(".block-name").first.click()
    f.check(w, std_row.locator(".block-body label", has_text="Name").count() == 0, "standard blocks have no name field")
    f.check(w, std_row.locator("text=Let a character card replace this").count() == 1, "card override option on the main prompt")
    foot = std_row.locator(".field-foot")
    foot.locator("span[title='Before macros are filled in']", has_text="token").wait_for(timeout=5000)
    tokens = foot.inner_text()
    f.check(w, "token" in tokens, f"token count under the content ({tokens!r})")
    std_row.locator(".block-name").first.click()

    # Depth has arrows (and the arrow keys).
    note = page.locator("li.block.custom", has_text="Author's note").first
    note.locator(".block-name").first.click()
    note.locator(".stepper button[title=More]").click()
    f.check(w, note.locator(".block-head .tag", has_text="depth 5").count() == 1, "the depth arrow raises the depth")
    note.locator(".stepper input").press("ArrowDown")
    f.check(w, note.locator(".block-head .tag", has_text="depth 4").count() == 1, "ArrowDown lowers it")
    note.locator(".block-name").first.click()

    # Macros in help text look like code.
    f.check(w, page.locator(".preset-main .hint code.ui", has_text="{{user}}").count() >= 1, "macros in hints are shown as code")

    # Drag the main prompt down two places, by its title bar. It's open: it
    # closes for the drag, and opens again after.
    std_row.locator(".block-name").first.click()
    page.locator(".preset-main > section > .blocks > li.block").first.scroll_into_view_if_needed()
    scroll0 = page.evaluate("document.querySelector('.page').scrollTop")
    first = page.locator(".preset-main > section > .blocks > li.block").first
    first_box = first.bounding_box()
    handle = first.locator(".block-name").first
    # Start the drag, then aim at the third block where it is once the
    # dragged one has closed.
    hb = handle.bounding_box()
    drag(page, handle, hb["y"] + hb["height"] / 2 + 8, steps=2)
    page.wait_for_timeout(100)
    f.check(w, abs(page.evaluate("document.querySelector('.page').scrollTop") - scroll0) < 2, "the list doesn't jump when the drag starts")
    third = page.locator(".preset-main > section > .blocks > li.block:not(.drag-source)").nth(2).bounding_box()
    target = third["y"] + third["height"] * 0.75
    for i in range(1, 9):
        page.mouse.move(hb["x"] + 20, hb["y"] + 8 + (target - hb["y"] - 8) * i / 8)
        page.wait_for_timeout(16)
    f.check(w, page.locator(".block-placeholder").count() == 1, "a placeholder marks the drop place")
    f.check(w, page.locator(".drag-ghost").count() == 1, "the dragged block follows the pointer")
    f.check(w, page.evaluate("document.body.classList.contains('dragging')"), "grabbing cursor while dragging")
    ph = page.locator(".block-placeholder").bounding_box()
    f.check(w, ph["height"] < 70, f"an open block closes while dragged ({ph['height']:.0f}px)")
    ghost = page.locator(".drag-ghost").bounding_box()
    f.check(w, ghost and ghost["height"] < 70 and page.locator(".drag-ghost .block-body").count() == 0,
            "...and so does the copy that follows the pointer")
    s.shot("preset-dragging", whole=False)
    slot = page.evaluate("""() => [...document.querySelectorAll('.preset-main > section > .blocks > li')]
        .filter(li => !li.classList.contains('drag-source')).findIndex(li => li.classList.contains('block-placeholder'))""")
    page.mouse.up()
    page.wait_for_timeout(200)
    names = block_names(page)
    f.check(w, slot >= 2 and "Main prompt" in names and names.index("Main prompt") == slot,
            f"dropped where the placeholder was (slot {slot}: {names[:4]})")
    f.check(w, page.locator(".block-placeholder, .drag-ghost").count() == 0 and not page.evaluate("document.body.classList.contains('dragging')"),
            "drag state cleaned up")
    f.check(w, page.locator("li.block", has_text="Main prompt").first.locator(".block-body").count() == 1,
            "it opens again when dropped (and the drag didn't toggle it)")
    page.locator("li.block", has_text="Main prompt").first.locator(".block-name").first.click()

    # Drag a custom block into the chat history, under the first bar.
    # It's off screen: hold the block at the bottom edge until the list
    # scrolls it into view, as a person would.
    row = page.locator(".preset-main > section > .blocks > li.block.custom").first
    handle = row.locator(".handle").first
    handle.scroll_into_view_if_needed()
    vh = page.viewport_size["height"]
    drag(page, handle, vh - 12)
    bar_loc = page.locator(".depth-bar").nth(1)
    for _ in range(300):
        bar = bar_loc.bounding_box()
        if bar and bar["y"] + bar["height"] + 60 < vh - 60:
            break
        page.mouse.move(40, vh - 12)
        page.wait_for_timeout(16)
    f.check(w, bar and bar["y"] < vh - 60, "holding a block at the edge scrolls the list")
    # Aim at the bar as it is now, each step: the list may still be
    # scrolling while the pointer leaves the edge.
    y = vh - 12
    for i in range(1, 9):
        live = bar_loc.bounding_box() or bar
        target = live["y"] + live["height"] + 4
        y = y + (target - y) * i / 8 if i < 8 else target
        page.mouse.move(40, y)
        page.wait_for_timeout(16)
    for _ in range(5):  # settle on it once the list has stopped
        live = bar_loc.bounding_box() or bar
        page.mouse.move(40, live["y"] + live["height"] + 4)
        page.wait_for_timeout(32)
    page.mouse.up()
    page.wait_for_timeout(200)
    nested = block_names(page, nested=True)
    f.check(w, "Style guide 2" in nested, f"a block dragged into the chat history goes inside it ({nested})")

    # Arrow buttons.
    row = page.locator(".blocks.nested > li.block", has_text="Last reminder").first
    row.locator("button[title='Move up']").click()
    page.wait_for_timeout(100)
    f.check(w, block_names(page, nested=True).index("Last reminder") < 2, "move up crosses into the group above")

    # Dragging the chat history closes the blocks inside it; canceling (Escape) opens them again.
    inner = page.locator(".blocks.nested > li.block", has_text="Last reminder").first
    inner.locator(".block-name").first.click()
    hist_handle = page.locator("li.block", has=page.locator(".blocks.nested")).first.locator(":scope > .block-head .handle")
    hy = hist_handle.bounding_box()
    drag(page, hist_handle, hy["y"] - 40, steps=4)
    page.wait_for_timeout(100)
    f.check(w, page.locator(".blocks.nested .block-body").count() == 0, "dragging the history closes the blocks in it")
    page.keyboard.press("Escape")
    page.mouse.up()
    page.wait_for_timeout(100)
    f.check(w, inner.locator(".block-body").count() == 1, "...and they open again after")
    inner.locator(".block-name").first.click()

    # Sampling per provider.
    sel = page.locator("select[aria-label=Provider]")
    f.check(w, "(current)" in sel.locator("option:checked").inner_text(), "sampling starts on the current provider")
    sel.select_option(label="Anthropic (Claude)")
    page.wait_for_timeout(100)
    field = lambda label: page.locator(".field", has=page.locator(".field-label", has_text=label))
    f.check(w, field("Frequency penalty").count() == 0, "settings Anthropic doesn't use are hidden")
    page.locator("label", has_text="Show settings this provider doesn't use").locator("input").check()
    f.check(w, field("Frequency penalty").locator(".tag.warn").count() == 1, "...and shown as not sent")
    f.check(w, field("Temperature").locator(".tag", has_text="all providers").count() == 1, "settings sent to all providers are marked")

    # Settings with a range: a slider that follows the provider, the number, and a clear button.
    temp = field("Temperature").locator("input[inputmode=decimal]")
    slider = field("Temperature").locator("input[type=range]")
    f.check(w, slider.get_attribute("max") == "1" and field("Temperature").locator(".hint", has_text="0 to 1").count() == 1,
            "Claude's temperature goes to 1")
    temp.fill("1.5")
    temp.blur()
    f.check(w, appears(field("Temperature").locator(".hint", has_text="Sent as 1")), "a value past the range says what's sent")
    sel.select_option(label="OpenAI")
    page.wait_for_timeout(100)
    f.check(w, slider.get_attribute("max") == "2" and field("Temperature").locator(".hint", has_text="Sent as").count() == 0,
            "...and OpenAI's goes to 2")
    f.check(w, field("Frequency penalty").locator(".tag.warn").count() == 0, "tags follow the provider shown")
    field("Temperature").locator("button[title^=Clear]").click()
    f.check(w, temp.input_value() == "" and "unset" in (field("Temperature").locator(".range-field").get_attribute("class") or "")
            and slider.input_value() == "0", f"clearing leaves the default, the slider at its lowest ({slider.input_value()})")
    slider.fill("0.3")
    f.check(w, temp.input_value() == "0.3", "the slider sets the number")

    # A number field keeps what's typed.
    temp.fill("0.")
    page.wait_for_timeout(50)
    f.check(w, temp.input_value() == "0.", "typing '0.' isn't rewritten")
    temp.fill("0.75")

    # Reply options: showing reasoning only matters when there is some.
    reasoning = field("Reasoning").locator("select")
    show = page.locator("label", has_text="Show reasoning")
    f.check(w, show.count() == 1, "showing reasoning is offered")
    reasoning.select_option(label="Off")
    f.check(w, show.count() == 0, "...but not with reasoning off")
    reasoning.select_option(label="High")
    page.locator("section", has=page.locator("h2", has_text="Replies")).scroll_into_view_if_needed()
    s.shot("preset-replies", whole=False)

    # (i) explanations.
    page.locator(".info[role=button]").first.click()
    f.check(w, page.locator(".modal").count() == 1, "(i) opens an explanation")
    page.keyboard.press("Escape")
    f.check(w, page.locator(".modal").count() == 0, "Escape closes it")

    # Adding blocks: every standard one is there already.
    page.locator("button", has_text="Standard block").click()
    f.check(w, page.locator(".add-standard .menu-note", has_text="Every standard block").count() == 1,
            "the standard block menu says when all are added")
    page.mouse.click(5, 5)
    f.check(w, page.locator(".add-standard .menu-items").count() == 0, "...and closes on a click elsewhere")
    before = page.locator("li.block.custom").count()
    page.locator("button", has_text="Custom block").click()
    f.check(w, page.locator("li.block.custom").count() == before + 1, "Custom block adds one")
    s.shot("preset-added", whole=False)

    wait_saved(page)
    s.page_pass("preset-after", f"/presets/{ids['preset']}")
    names = block_names(page, nested=True)
    f.check(w, "Style guide 2" in names, "the new order was saved")


def check_lorebook(s, ids):
    print(f"- {s.name} lorebook entries")
    s.goto(f"/lorebooks/{ids['world']}")
    page, f, w = s.page, s.failures, s.where("lorebook")
    f.check(w, page.locator("label", has=page.locator(".field-label", has_text="Description")).locator("textarea").count() == 1,
            "the book's description is a text area")
    entry = page.locator("li.entry").first
    box, parent = entry.bounding_box(), page.locator("ul.entries").bounding_box()
    f.check(w, box["x"] + box["width"] <= parent["x"] + parent["width"] + 1, "an entry with many keywords stays inside the list")
    head = entry.locator(".entry-head").bounding_box()
    f.check(w, head["height"] < 140, f"its header stays compact ({head['height']:.0f}px)")
    # Export and Delete side by side, at the end of the book's own panel.
    actions = page.locator("section.card .row", has=page.locator("a.button[download]"))
    export = actions.locator("a.button[download]", has_text="Export")
    f.check(w, export.count() == 1 and export.get_attribute("href") == f"/api/lorebooks/{ids['world']}/export"
            and actions.locator("button", has_text="Delete").count() == 1, "the book's panel has Export and Delete side by side")
    f.check(w, page.locator(".page-head a[download]").count() == 0, "not in the header")
    # Keywords: one chip each, commas and all.
    entry.locator(".block-name").click()
    keys = entry.locator(".field[role=group]", has=page.locator(".field-label", has_text=re.compile("^Keywords")))
    chips = lambda: [c.inner_text().strip() for c in keys.locator(".chip-text").all()]
    before = chips()
    for key in ["alpha", "Smith, John"]:
        keys.locator("input[aria-label='Add a keyword']").fill(key)
        keys.locator("input[aria-label='Add a keyword']").press("Enter")
    f.check(w, chips() == before + ["alpha", "Smith, John"], f"a keyword can have a comma ({chips()[-3:]})")
    f.check(w, keys.locator("input[aria-label='Add a keyword']").input_value() == "", "and the box empties")
    keys.locator("button[aria-label='Remove keyword Smith, John']").click()
    f.check(w, chips() == before + ["alpha"], "× removes a keyword")
    # The decorators' explanation lists them, as code.
    entry.locator("[aria-label='About Content']").click()
    items = page.locator(".modal .info-list li")
    f.check(w, items.count() >= 5 and items.first.locator("code").inner_text().startswith("@@"),
            f"the content's (i) lists the decorators as code, one a line ({items.count()})")
    page.keyboard.press("Escape")
    keys.locator(".chip-text", has_text="alpha").click()
    f.check(w, keys.locator("input[aria-label='Add a keyword']").input_value() == "alpha" and "alpha" not in chips(),
            "clicking a keyword puts it back in the box to edit")
    keys.locator("input[aria-label='Add a keyword']").fill("alphabet")
    keys.locator("button[title='Add this keyword']").click()
    entry.locator(".block-name").click()
    entry.locator(".block-name").click()
    f.check(w, chips() == before + ["alphabet"], f"reopened entry shows the edit ({chips()[-2:]})")
    wait_saved(page)
    book = s.context.request.get(f"/api/lorebooks/{ids['world']}").json()
    f.check(w, any("alphabet" in e["keys"] for e in book["entries"]), "and it's saved")
    s.shot("lorebook-entry-open")
    s.layout("lorebook entry open")
    # The list of books: rows don't underline on hover.
    s.goto("/lorebooks")
    link = page.locator(".list-item a.grow").first
    link.hover()
    f.check(w, link.evaluate("e => getComputedStyle(e).textDecorationLine") == "none", "list rows don't underline on hover")
    s.no_errors("lorebook")


def check_model_picker(s, ids):
    print(f"- {s.name} model picker")
    s.goto("/connections")
    page, f, w = s.page, s.failures, s.where("model picker")
    page.locator("article.card", has_text="Mock").locator("a", has_text="Edit").click()
    page.wait_for_url("**/connections/*", timeout=5000)
    f.check(w, appears(page.locator(".page-head h1", has_text="Edit connection")), "Edit opens the connection's own page")
    model = page.locator(".combobox > input").first
    model.fill("my-own-model")
    f.check(w, page.locator(".search-pop").count() == 0, "typing a model doesn't open the list")
    f.check(w, model.input_value() == "my-own-model", "any text can be typed")
    page.locator(".combobox-toggle").click()
    page.wait_for_selector(".combobox-list li[role=option]", timeout=5000)
    opts = page.locator(".combobox-list li[role=option]")
    f.check(w, opts.count() == 83, f"lists the provider's models ({opts.count()})")
    search = page.locator(".search-pop input")
    f.check(w, search.evaluate("e => e === document.activeElement"), "the list has its own search box, focused")
    search.fill("othr")
    page.wait_for_timeout(100)
    items = opts.all_inner_texts()
    f.check(w, items and "other-model" in items[0], f"fuzzy search ({items})")
    f.check(w, model.input_value() == "my-own-model", "searching doesn't change the value")
    s.shot("model-picker", whole=False)
    search.press("Enter")
    f.check(w, model.input_value() == "other-model" and page.locator(".search-pop").count() == 0, "Enter picks the match and closes")
    page.locator(".combobox-toggle").click()
    f.check(w, page.locator(".combobox-list li[aria-selected=true]", has_text="other-model").count() == 1, "the current model is ticked")
    page.wait_for_timeout(100)
    f.check(w, picked_centred(page), "the list opens with the current model highlighted, in the middle")
    page.keyboard.press("Escape")
    f.check(w, page.locator(".search-pop").count() == 0, "Escape closes the list")
    # Test tries the settings as they are in the form, before saving.
    page.locator("form.card button", has_text="Test").click()
    f.check(w, appears(page.locator("form.card .result .ok"), timeout=10_000), "Test in the editor shows the reply")
    f.check(w, '"other-model"' in mock_last(), "and uses the unsaved model")
    s.no_errors("model picker")


def check_personas(s, ids):
    print(f"- {s.name} personas")
    s.goto("/settings")
    page, f, w = s.page, s.failures, s.where("personas")
    defaults = page.locator("section", has=page.locator("h2", has_text="Defaults"))
    persona = defaults.locator("button.choose-button[aria-label=Persona]")
    f.check(w, "Mo" in persona.inner_text(), f"Settings shows the default persona ({persona.inner_text()!r})")
    preset = defaults.locator("button.choose-button[aria-label=Preset]").inner_text().strip()
    f.check(w, preset and "Choose" not in preset, f"the preset picker names the preset ({preset!r})")
    defaults.locator("button.choose-button[aria-label=Connection]").click()
    f.check(w, page.locator(".search-pop li[role=option]").count() >= 1, "connections are picked from a list")
    page.keyboard.press("Escape")
    edges = [defaults.locator(f"button.choose-button[aria-label={n}]").bounding_box() for n in ["Persona", "Connection", "Preset"]]
    f.check(w, len({(round(b["x"]), round(b["width"])) for b in edges}) == 1,
            f"the three pickers line up ({[(round(b['x']), round(b['width'])) for b in edges]})")
    links = {a.inner_text().strip(): a.get_attribute("href") for a in defaults.locator("a.button").all()}
    f.check(w, links == {"Edit personas": "/personas", "Edit connections": "/connections", "Edit presets": "/presets"},
            f"each default opens its page ({links})")
    f.check(w, page.locator("h2", has_text="Global lorebooks").count() == 1, "global lorebooks are called that")
    account = page.locator("section", has=page.locator("h2", has_text="Account")).inner_text()
    f.check(w, "tester admin" in account, "a space before the admin tag")
    persona.click()
    page.locator(".search-pop li[role=option]", has_text="Sir Reginald").click()
    wait_saved(page)
    f.check(w, s.context.request.get("/api/settings").json()["persona_id"] is not None
            and "Sir Reginald" in persona.inner_text(), "the default persona is picked there")
    persona.click()
    page.locator(".search-pop li[role=option]", has_text="Mo").click()
    wait_saved(page)
    s.goto("/personas")
    cards = page.locator(".persona")
    f.check(w, cards.count() == 2, f"both personas listed ({cards.count()})")
    f.check(w, page.locator(".persona.active", has_text="Mo").count() == 1, "the default persona is marked")
    # The order is a setting too, but not the personas': Revert stays off.
    revert = page.locator("button", has_text="Revert changes")
    page.locator(".list-bar .list-sort").select_option("name")
    page.wait_for_function("() => !!document.querySelector('.persona')", timeout=5000)
    page.wait_for_timeout(800)
    f.check(w, revert.is_disabled(), "changing the order leaves nothing to revert")
    page.locator(".list-bar .list-sort").select_option("used")
    page.wait_for_timeout(800)
    f.check(w, page.locator(".persona-body").count() == 0, "personas start as one line each")
    page.locator(".persona-row", has_text="Sir Reginald").click()
    f.check(w, page.locator(".persona.open", has_text="Sir Reginald").count() == 1, "clicking one opens it")
    page.wait_for_timeout(300)  # opened all the way, so it has somewhere to fold shut from
    page.locator("button", has_text="New persona").click()
    f.check(w, page.locator(".persona.open .persona-body").count() == 1, "only one is open at a time")
    folding = page.locator(".persona:not(.open) .persona-body").count()
    page.wait_for_timeout(400)
    f.check(w, folding == 1 and page.locator(".persona-body").count() == 1, f"the other folds shut, then is gone ({folding})")
    # So do <details>: partway open, then partway shut.
    heights = page.evaluate("""async () => {
        const d = document.createElement('details');
        d.innerHTML = '<summary>More</summary><div style="height: 200px"></div>';
        document.querySelector('.page').append(d);
        const h = () => d.getBoundingClientRect().height, later = () => new Promise(r => setTimeout(r, 90));
        const shut = h();
        d.querySelector('summary').click(); await later(); const opening = h();
        await later(); await later(); const open = h();
        d.querySelector('summary').click(); await later(); const shutting = h(), still = d.open;
        await later(); await later(); const after = [h(), d.open];
        d.remove();
        return [shut, opening, open, shutting, still, after];
    }""")
    shut, opening, full, shutting, still, after = heights
    f.check(w, shut < opening < full and full >= shut + 200 and shut < shutting < full and still and after == [shut, False],
            f"<details> fold open and shut ({heights})")
    new = page.locator(".persona.open")
    new.locator("label", has_text="Name").locator("input").fill("Vex")
    new.locator("label", has_text="Description").locator("textarea").fill("A thief.")
    wait_saved(page)
    f.check(w, page.locator(".persona").count() == 3, "a new persona can be added")
    f.check(w, page.locator(".persona-row", has_text="Vex").locator("text=A thief.").count() == 1, "its line shows the description")
    page.locator("[aria-label='About Personas']").click()
    modal = page.locator(".modal[aria-label=Personas]")
    weight = modal.locator(".modal-body p").first.evaluate("e => getComputedStyle(e).fontWeight")
    f.check(w, weight == "400", f"the (i) explanation isn't bold ({weight})")
    f.check(w, modal.evaluate("e => !e.closest('h1')"), "dialogs open at the page root, not inside what opened them")
    page.keyboard.press("Escape")
    s.shot("personas")
    s.layout("personas")
    # Switch persona from the chat.
    s.goto(f"/chat/{ids['chat']}")
    f.check(w, page.locator(".composer-wrap .composer-avatar .avatar").count() == 1, "your persona's picture is beside the message box")
    tools = page.locator(".composer-wrap .tools")
    order = tools.evaluate("t => [...t.children].map(c => c.className || c.tagName)")
    f.check(w, "choose" in order[0] and "reply-with" in order[-1], f"who you write as on the left, what replies use on the right ({order})")
    ring, connection = tools.locator(".context-ring").bounding_box(), tools.locator(".choose", has_text="Mock").first.bounding_box()
    f.check(w, ring and connection and abs((ring["y"] + ring["height"] / 2) - (connection["y"] + connection["height"] / 2)) < 4
            and ring["x"] < connection["x"], f"how full the prompt is, before the connection on its line ({ring}, {connection})")
    picker = page.locator("button.choose-button[aria-label='Write as']")
    f.check(w, picker.count() == 1, "the chat has a picker for who you write as")
    def choose(name):
        picker.click()
        page.locator(".search-pop li[role=option]", has_text=name).click()
        page.wait_for_timeout(300)
    if picker.count():
        choose("Sir Reginald")
        f.check(w, "Sir Reginald" in picker.inner_text(), "the picker shows the chosen persona")
        prompt = s.context.request.post(f"/api/chats/{ids['chat']}/prompt", data={}).json()
        text = json.dumps(prompt)
        f.check(w, "A knight." in text and "Sir Reginald" in text, "the prompt uses the chosen persona")
        choose("Mo")
    s.no_errors("personas")


def watch_top(page, selector):
    """Note, from now, where the first element matching `selector` is on
    screen in each frame that's painted; `moved_by` says how far it strayed.
    A frame is read after its last animation callback, as it's painted:
    the page may put something right in a callback before the paint."""
    page.evaluate("""sel => {
        const at = () => { const e = document.querySelector(sel); return e ? e.getBoundingClientRect().top : null; };
        const w = window.__watch = { start: at(), frames: new Map(), live: true };
        if (!window.__rafWrapped) {
            window.__rafWrapped = true;
            const raf = window.requestAnimationFrame.bind(window);
            window.requestAnimationFrame = cb => raf(t => {
                try { cb(t); } finally {
                    const v = window.__watch;
                    if (v && v.live) v.frames.set(t, v.at());
                }
            });
        }
        w.at = at;
        const tick = () => { if (w.live) window.requestAnimationFrame(tick); };
        window.requestAnimationFrame(tick);
    }""", selector)


def moved_by(page):
    return page.evaluate("""() => {
        const w = window.__watch; w.live = false;
        const seen = [...w.frames.values()].filter(t => t !== null);
        const most = Math.max(0, ...seen.map(t => Math.abs(t - w.start)));
        return [most, w.start, [...new Set(seen)]];
    }""")


def check_chat_actions(s, ids):
    print(f"- {s.name} chat actions")
    s.goto(f"/chat/{ids['chat']}")
    page, f, w = s.page, s.failures, s.where("chat actions")
    page.wait_for_selector("article.msg")
    msgs = page.locator("article.msg")
    # Renaming: a pencil beside the title. Typed key by key, as a person
    # would: each key must add to the title, not replace it.
    head_avatar = lambda: page.locator(".chat-head .avatar").inner_text()
    letter = head_avatar()
    page.locator("button[title='Rename this chat']").click()
    box = page.locator(".chat-head input[aria-label='Chat title']")
    f.check(w, box.count() == 1, "the pencil turns the title into a text box")
    box.press("Control+a")
    box.press_sequentially("Tea and rain", delay=20)
    f.check(w, box.input_value() == "Tea and rain", f"typing adds to the title ({box.input_value()!r})")
    box.press("Enter")
    page.wait_for_timeout(300)
    f.check(w, "Tea and rain" in page.locator(".chat-title").inner_text(), "Enter renames the chat")
    # Without a picture it shows the character's initial, never the title's.
    f.check(w, head_avatar() == letter and head_avatar() in ("", "A"),
            f"the picture is the character's, whatever the title ({letter!r}, {head_avatar()!r})")

    # Only the last message has swipes; messages have Edit and a menu.
    f.check(w, page.locator(".swipes").count() == 1 and msgs.last.locator(".swipes").count() == 1,
            f"only the last message has the swipes bar ({page.locator('.swipes').count()})")
    first = msgs.first
    first.hover()
    f.check(w, first.locator(".actions button[title=Delete]").count() == 0, "no delete button on messages")
    f.check(w, first.locator(".actions button[title=Edit]").count() == 1 and first.locator(".actions button[aria-haspopup=menu]").count() == 1,
            "an edit button and a menu")
    page.wait_for_timeout(300)  # let the chat settle: a menu closes if its button scrolls away
    first.locator("button[aria-haspopup=menu]").click()
    items = page.locator(".action-menu [role=menuitem]").all_inner_texts()
    f.check(w, any("Swipes" in i for i in items) and not any("Delete this swipe" in i for i in items)
            and any("Add a message above" in i for i in items),
            f"an earlier message: swipes list, add above, no swipe delete ({items})")
    swipes_item = page.locator(".action-menu [role=menuitem]", has_text="Swipes")
    note = swipes_item.locator(".note")
    f.check(w, note.count() == 1 and note.inner_text().strip().isdigit(), "the Swipes item shows how many there are")
    swipes_item.click()
    modal = page.locator(".modal[aria-label=Swipes]")
    n = modal.locator(".swipe-item").count()
    f.check(w, note.count() == 0 and modal.locator("button[title='Delete this swipe'], button[title=\"The only swipe can't be deleted\"]").count() == n,
            f"the swipes list can always delete, even on an earlier message ({n} swipes)")
    page.keyboard.press("Escape")
    page.wait_for_timeout(200)

    # The message box is laid out like a message: picture at the top left.
    pic = page.locator(".composer-wrap .composer-avatar").bounding_box()
    tools = page.locator(".composer-wrap .tools").bounding_box()
    box = page.locator(".composer textarea").bounding_box()
    f.check(w, pic and tools and box and abs(pic["y"] - tools["y"]) <= 6 and pic["x"] + pic["width"] <= box["x"],
            f"your picture sits at the top left, beside the name and the box ({pic}, {tools})")
    msg_pic = msgs.first.locator(".avatar").bounding_box()
    f.check(w, msg_pic and pic and abs(msg_pic["width"] - pic["width"]) < 1 and abs(msg_pic["x"] - pic["x"]) < 1,
            f"...the same size and place as a message's ({msg_pic}, {pic})")

    # The composer: one row above the box, with who you write as and what
    # replies are written with; regenerating and continuing are on the reply.
    wrap = page.locator(".composer-wrap")
    f.check(w, wrap.locator(".tools .reply-with").count() == 1, "connection, model and preset sit in the row above the box")
    f.check(w, wrap.locator("button[aria-label=Regenerate], button[aria-label=Continue], button[aria-label=Post]").count() == 0,
            "no Post, Regenerate or Continue buttons by the box")
    f.check(w, page.locator(".choose.plain .choose-button .lead").count() == 0, "the picker beside your picture has no second picture")

    # Post (from the menu beside Send): your message, no reply (even an empty one).
    before = msgs.count()
    page.locator(".composer textarea").fill("Just setting the scene.")
    page.locator(".composer button[aria-label='More ways to send']").click()
    items = page.locator(".action-menu [role=menuitem]").all_inner_texts()
    f.check(w, len(items) == 1 and "Post" in items[0], f"the menu beside Send has Post ({items})")
    page.keyboard.press("Escape")
    send_menu(page, "Post")
    page.wait_for_timeout(600)
    f.check(w, msgs.count() == before + 1 and page.locator(".msg.streaming").count() == 0, "Post adds the message without a reply")
    send_menu(page, "Post")
    page.wait_for_timeout(500)
    f.check(w, msgs.count() == before + 2, "an empty message can be posted")
    f.check(w, msgs.last.locator(".swipes").count() == 0, "a message of yours has no swipes bar")

    # Writing as the character: Post is the main button; Send and Post and
    # continue are in the menu.
    page.locator("button.choose-button[aria-label='Write as']").click()
    options = page.locator(".search-pop li[role=option]").all_inner_texts()
    f.check(w, options and "Aki" in options[0], f"you can write as the character, listed first ({options})")
    page.locator(".search-pop li[role=option]", has_text="Aki").first.click()
    submit = page.locator(".composer button[type=submit]")
    f.check(w, submit.inner_text().strip() == "Post", f"as the character, the button is Post ({submit.inner_text()!r})")
    f.check(w, "Aki" in (page.locator(".composer textarea").get_attribute("placeholder") or ""), "the box says who you write as")
    page.locator(".composer button[aria-label='More ways to send']").click()
    items = page.locator(".action-menu [role=menuitem]").all_inner_texts()
    f.check(w, any("Send" in i for i in items) and any("Post and continue" in i for i in items), f"its menu has Send and Post and continue ({items})")
    page.keyboard.press("Escape")
    before = msgs.count()
    page.locator(".composer textarea").fill("The kettle whistles.")
    send_menu(page, "Post and continue")
    page.wait_for_selector(".composer button.danger", timeout=8000)  # writing (into the message itself)
    page.wait_for_selector(".composer button[type=submit]", timeout=20_000)
    page.wait_for_timeout(300)
    last_text = msgs.last.inner_text()
    f.check(w, msgs.count() == before + 1 and msgs.last.evaluate("e => e.classList.contains('char')")
            and "The kettle whistles." in last_text and "She looks up" in last_text,
            f"Post and continue adds the character's message and carries it on ({msgs.count() - before} added)")
    s.shot("chat-write-as-character", whole=False)
    page.locator(".composer textarea").fill("A second line from Aki.")
    page.locator(".composer button[type=submit]").click()
    page.wait_for_timeout(600)
    f.check(w, msgs.count() == before + 2 and msgs.last.evaluate("e => e.classList.contains('char')")
            and page.locator(".msg.streaming").count() == 0, "Post as the character adds its message, no reply")
    page.locator("button.choose-button[aria-label='Write as']").click()
    page.locator(".search-pop li[role=option]", has_text="Mo").first.click()
    f.check(w, page.locator(".composer button[type=submit]").inner_text().strip() == "Send", "back to a persona, the button is Send")
    # The last reply can be continued from its own buttons.
    bar = msgs.last.locator(".swipes")
    cont = bar.locator("button[title^=Continue]")
    f.check(w, cont.count() == 1 and bar.locator("button[title^='Generate a new swipe']").count() == 1,
            "the last reply has Regenerate and Continue")
    length = len(msgs.last.inner_text())
    cont.click()
    page.wait_for_selector(".composer button.danger", timeout=8000)
    page.wait_for_selector(".composer button[type=submit]", timeout=20_000)
    page.wait_for_timeout(300)
    f.check(w, len(msgs.last.inner_text()) > length and msgs.count() == before + 2, "Continue makes it longer")
    # Tidy up for what follows: the messages are yours again.
    for _ in range(2):
        last = msgs.last
        last.hover()
        last.locator("button[aria-haspopup=menu]").click()
        page.locator(".action-menu [role=menuitem]", has_text="Delete message").click()
        answer(page)
        page.wait_for_timeout(400)

    # Edit mode: Save/Cancel, moving, inserting and the author in the header;
    # the typed text survives all of them.
    last = msgs.last
    last.hover()
    last.locator("button[title=Edit]").click()
    head = msgs.last.locator("header")
    for title in ["Move up", "Move down"]:
        f.check(w, head.locator(f"button[title='{title}']").count() == 1, f"editing shows {title!r}")
    f.check(w, head.locator(".choose-button .lead").count() == 0, "the author picker has no second picture")
    f.check(w, head.locator("button", has_text="Save").count() == 1 and head.locator("button", has_text="Cancel").count() == 1,
            "Save and Cancel are in the header")
    page.locator("textarea.edit").fill("Draft that must survive")
    watch_top(page, "article.msg.editing")
    head.locator("button[title='Move up']").click()
    page.wait_for_timeout(400)
    stray, start, seen = moved_by(page)
    f.check(w, stray <= 2, f"moving it doesn't jump it about on screen ({stray}px: {start} {seen})")
    area = page.locator("textarea.edit")
    f.check(w, area.count() == 1 and area.input_value() == "Draft that must survive", "moving keeps the edit open, text and all")
    editing = page.locator("article.msg.editing")
    idx = page.evaluate("[...document.querySelectorAll('article.msg')].findIndex(e => e.classList.contains('editing'))")
    f.check(w, idx == msgs.count() - 2, f"it moved up one ({idx} of {msgs.count()})")
    editing.locator("button[aria-label=Author]").click()
    authors = page.locator(".search-pop li[role=option]").all_inner_texts()
    f.check(w, len(authors) == 2 and "Aki" in authors[0] and "Mo" in authors[1],
            f"the chat's character, then your persona; not personas that haven't written here ({authors})")
    f.check(w, page.locator(".search-pop .author-several").count() == 0, "no Several characters with one character")
    page.locator(".search-pop li[role=option]").first.click()
    page.wait_for_timeout(400)
    editing = page.locator("article.msg.editing")
    f.check(w, editing.locator("button[aria-label=Author]").inner_text().strip() == "Aki", "the picker shows the new author")
    f.check(w, not editing.evaluate("e => e.classList.contains('char')"), "but it isn't changed before Save")
    f.check(w, page.locator("textarea.edit").input_value() == "Draft that must survive", "...and the text is still there")
    bgs = page.evaluate("[...document.querySelectorAll('article.msg')].map(e => [e.classList.contains('editing'), e.classList.contains('char'), getComputedStyle(e).backgroundColor])")
    f.check(w, all(bg == next(b for e, c, b in bgs if not e and c == char) for e, char, bg in bgs if e),
            f"a message looks the same while it's edited ({bgs})")
    s.shot("chat-editing", whole=False)
    editing.locator("button", has_text="Save").click()
    page.wait_for_timeout(400)
    f.check(w, page.locator("textarea.edit").count() == 0 and page.locator("article.msg", has_text="Draft that must survive").count() == 1,
            "Save in the header saves")
    f.check(w, page.locator("article.msg.char", has_text="Draft that must survive").count() == 1,
            "and Save changes the author with the text")

    # Add a message above (from the menu): it opens, empty, to be written.
    count = msgs.count()
    target = page.locator("article.msg", has_text="Draft that must survive")
    target.hover()
    target.locator("button[aria-haspopup=menu]").click()
    page.locator(".action-menu [role=menuitem]", has_text="Add a message above").click()
    page.wait_for_timeout(500)
    f.check(w, msgs.count() == count + 1, "a message can be added above")
    f.check(w, page.locator("textarea.edit").count() == 1 and page.locator("textarea.edit").input_value() == "",
            "the new message opens for writing")
    page.locator("article.msg.editing").locator("button", has_text="Cancel").click()
    page.wait_for_timeout(500)
    f.check(w, msgs.count() == count, f"Cancel takes the new message away again ({msgs.count()} messages, {count} before)")
    # Written and saved, it stays; canceling a later edit of it doesn't delete it.
    target.hover()
    target.locator("button[aria-haspopup=menu]").click()
    page.locator(".action-menu [role=menuitem]", has_text="Add a message above").click()
    page.locator("textarea.edit").wait_for()
    page.locator("textarea.edit").fill("Written above")
    page.locator("article.msg.editing").locator("button", has_text="Save").first.click()
    page.wait_for_timeout(400)
    added = page.locator("article.msg", has_text="Written above")
    added.hover()
    added.locator("button[title=Edit]").click()
    page.locator("article.msg.editing").locator("button", has_text="Cancel").click()
    page.wait_for_timeout(400)
    f.check(w, msgs.count() == count + 1 and added.count() == 1, "a saved one stays, also after canceling an edit")

    # Swipes: a button for a new one, arrows only move between them.
    send(page, "Tell me about the tea.")
    bar = msgs.last.locator(".swipes")
    f.check(w, bar.locator("button[title^='Next swipe']").is_disabled(), "the right arrow doesn't write a new swipe")
    bar.locator("button[title^='Generate a new swipe']").click()
    page.wait_for_function("() => document.querySelector('.swipe-count')?.textContent.trim() === '2/2'", timeout=20_000)
    page.wait_for_selector(".composer button[type=submit]", timeout=20_000)
    bar = msgs.last.locator(".swipes")
    bar.locator(".swipe-count").click()
    modal = page.locator(".modal[aria-label=Swipes]")
    f.check(w, modal.locator(".swipe-item").count() == 2, "the count opens the list of swipes")
    f.check(w, modal.locator(".swipe-item").nth(1).evaluate("e => e.classList.contains('shown')"), "the shown one is marked")
    modal.locator(".swipe-item").nth(1).locator("button[title='Move up']").click()
    page.wait_for_timeout(400)
    f.check(w, modal.locator(".swipe-item").count() == 2 and modal.locator(".swipe-item").nth(0).evaluate("e => e.classList.contains('shown')"),
            "swipes can be reordered, and the list stays open")
    modal.locator("button", has_text="New swipe").click()
    page.wait_for_timeout(400)
    f.check(w, modal.locator(".swipe-item").count() == 3 and modal.locator(".swipe-item").nth(2).evaluate("e => e.classList.contains('shown')"),
            "New swipe adds an empty one at the end, shown")
    s.shot("chat-swipes", whole=False)
    page.keyboard.press("Escape")
    page.wait_for_timeout(200)
    last = msgs.last
    last.hover()
    last.locator("button[aria-haspopup=menu]").click()
    items = page.locator(".action-menu [role=menuitem]").all_inner_texts()
    f.check(w, any("Delete this swipe" in i for i in items) and any("Delete message" in i for i in items)
            and any("Swipes" in i for i in items), f"the last message's menu has the deletes and swipes ({items})")
    item = page.locator(".action-menu [role=menuitem]").first
    label, icon = item.locator("span.grow").bounding_box(), item.locator(":scope > svg").bounding_box()
    f.check(w, label and icon and label["x"] - (icon["x"] + icon["width"]) < 16, f"menu labels sit right after their icons ({label}, {icon})")
    menu_box = page.locator(".action-menu").bounding_box()
    vw, vh = page.viewport_size["width"], page.viewport_size["height"]
    f.check(w, menu_box and menu_box["x"] >= 0 and menu_box["x"] + menu_box["width"] <= vw and menu_box["y"] + menu_box["height"] <= vh,
            f"the menu fits on screen ({menu_box})")
    s.shot("chat-menu", whole=False)
    page.keyboard.press("Escape")
    f.check(w, page.locator(".action-menu").count() == 0, "Escape closes the menu")
    # It follows its button as the chat scrolls, and closes once the button
    # is out of sight.
    last.locator("button[aria-haspopup=menu]").click()
    top = page.locator(".action-menu").bounding_box()["y"]
    page.locator(".messages").evaluate("e => e.scrollBy(0, -30)")
    page.wait_for_timeout(150)
    moved = page.locator(".action-menu").bounding_box()
    btn = last.locator("button[aria-haspopup=menu]").bounding_box()
    # Still against its button: below it, or above when there's no room below.
    attached = moved is not None and btn is not None and (
        abs(moved["y"] - top - 30) <= 2 or abs(moved["y"] + moved["height"] - btn["y"]) <= 8)
    f.check(w, attached, f"the menu follows a small scroll ({top} -> {moved}, button {btn})")
    page.locator(".messages").evaluate("e => e.scrollTo(0, 0)")
    page.wait_for_timeout(150)
    f.check(w, page.locator(".action-menu").count() == 0, "and closes when its button scrolls away")
    s.layout("chat actions")
    s.no_errors("chat actions")


def check_chat_layout(s, ids):
    print(f"- {s.name} chat layout")
    s.goto(f"/chat/{ids['chat']}")
    page, f, w = s.page, s.failures, s.where("chat layout")
    page.wait_for_selector("article.msg")
    phone = page.viewport_size["width"] <= 600
    pic = page.locator("article.msg .avatar").first.bounding_box()
    f.check(w, pic["width"] >= (48 if phone else 80) - 1, f"pictures in the chat are big ({pic['width']:.0f}px)")
    # The empty box fills the height beside the picture.
    mine = page.locator(".composer-avatar .avatar").bounding_box()
    box = page.locator(".composer textarea").bounding_box()
    f.check(w, abs(mine["width"] - pic["width"]) < 1, "the picture by the box is as big as the messages'")
    if not phone:  # on a phone the pickers take two rows, already as tall
        bottom, pic_bottom = box["y"] + box["height"], mine["y"] + mine["height"]
        f.check(w, abs(bottom - pic_bottom) <= 3, f"the empty box reaches the bottom of the picture ({bottom:.0f} vs {pic_bottom:.0f})")
    # The header: as it narrows, the tools and ✕ go to the next row together.
    size = page.viewport_size
    split = []
    for width in range(1280 if not phone else 600, 299, -20):
        page.set_viewport_size({"width": width, "height": size["height"]})
        page.wait_for_timeout(30)
        rows = page.evaluate("""() => {
            const y = s => Math.round(document.querySelector(s).getBoundingClientRect().top);
            return [y('.chat-title, .chat-head .rename'), y('.chat-tools .button'), y('.chat-close')];
        }""")
        if rows[1] != rows[2] and abs(rows[1] - rows[2]) > 8:
            split.append((width, rows))
        if width in (1000, 520, 340):
            page.locator(".chat-head").screenshot(path=s.out / f"{s.name}-chat-head-{width}.png")
    page.set_viewport_size(size)
    f.check(w, not split, f"the first tool and ✕ stay on one row at every width ({split[:3]})")
    # Two columns need room: in a small window a page opened from the chat
    # covers it.
    if not phone:
        page.set_viewport_size({"width": 760, "height": size["height"]})
        page.locator(".chat-tools a", has_text="Preset").click()
        page.wait_for_selector(".side-panel.open .page-head")
        panel = page.locator(".side-panel.open").bounding_box()
        f.check(w, panel["x"] <= 1 and panel["width"] >= 759, f"at 760px a panel covers the chat ({panel})")
        page.set_viewport_size(size)
        page.go_back()
    s.no_errors("chat layout")


def check_keyring(s, ids):
    print(f"- {s.name} keyring")
    s.goto("/keys")
    page, f, w = s.page, s.failures, s.where("keyring")
    row = page.locator(".key-row", has_text="Anthropic")
    f.check(w, appears(row), "keys are listed by name, on their own page")
    text = row.inner_text()
    f.check(w, "sk-…abcd" in text and "used by Claude" in text and "0123456789" not in text,
            f"with a hint, never the key, and what uses it ({text!r})")
    page.locator(".page-head button", has_text="New key").click()
    editor = page.locator(".new-key")
    editor.locator("input").first.fill("Spare")
    editor.locator(".secret-input input").fill("spare-secret-1111")
    editor.locator("button", has_text="Add to keyring").click()
    f.check(w, appears(page.locator(".key-row", has_text="Spare")), "a key can be added on the keys page")
    page.locator(".list-bar input.search").fill("spare")
    page.wait_for_function("document.querySelectorAll('.key-row').length === 1", timeout=5000)
    f.check(w, page.locator(".key-row", has_text="Spare").count() == 1, "keys can be searched")
    page.locator(".list-bar input.search").fill("")
    spare = page.locator(".key-row", has_text="Spare")
    spare.locator("button[title=Delete]").click()
    page.locator(".modal.dialog").wait_for()
    s.shot("dialog", whole=False)
    f.check(w, "Delete this key" in answer(page, yes=False), "deleting asks first, in the app's own dialog")
    spare.locator("button[title=Delete]").click()
    page.locator(".modal.dialog").wait_for()
    page.keyboard.press("Escape")
    page.locator(".modal.dialog").wait_for(state="detached")
    f.check(w, spare.count() == 1, "Cancel and Esc keep it")
    spare.locator("button[title=Delete]").click()
    answer(page)
    spare.wait_for(state="detached")
    f.check(w, spare.count() == 0, "and yes deletes it")
    page.wait_for_timeout(300)
    s.goto("/connections")
    f.check(w, page.locator("h1").inner_text() == "Connections", "the page is called Connections")
    mock = page.locator("article.card", has_text="Mock")
    claude = page.locator("article.card", has_text="Claude")
    appears(mock.locator(".tag.accent"))
    f.check(w, mock.locator(".tag.accent", has_text="default").count() == 1 and claude.locator(".tag.accent").count() == 0
            and mock.locator("button", has_text="Make default").count() == 0,
            "the default connection is marked")
    claude.locator("button", has_text="Make default").click()
    f.check(w, appears(claude.locator(".tag.accent", has_text="default")) and mock.locator(".tag.accent").count() == 0,
            "another can be made the default")
    claude_id = next(c["id"] for c in s.context.request.get("/api/connections").json() if c["name"] == "Claude")
    f.check(w, s.context.request.get("/api/settings").json()["connection_id"] == claude_id, "the one in Settings")
    mock.locator("button", has_text="Make default").click()
    appears(mock.locator(".tag.accent", has_text="default"))
    f.check(w, "key: Anthropic" in page.locator("article.card", has_text="Claude").inner_text(), "a connection names its key")
    f.check(w, page.locator(".page-head a", has_text="Manage keys").get_attribute("href") == "/keys",
            "the connections page links to the keys")
    page.locator("article.card", has_text="Mock").locator("a", has_text="Edit").click()
    form = page.locator("form.card")
    manage = form.locator("a", has_text="Manage keys")
    f.check(w, appears(manage) and manage.count() == 1 and manage.evaluate("e => e.previousElementSibling.textContent.includes('New key')"),
            "Manage keys is next to New key")
    form.locator("label", has_text="Name").locator("input").first.fill("Mock, renamed")
    manage.click()
    asked = answer(page, yes=False)
    page.wait_for_timeout(200)
    f.check(w, "Leave without saving" in asked and "/connections/" in page.url,
            f"leaving with unsaved changes asks first, and can stay ({asked!r})")
    form.locator("label", has_text="Name").locator("input").first.fill("Mock")
    form.locator("button", has_text="New key").click()
    editor = form.locator(".new-key")
    editor.locator("input").first.fill("Local server")
    secret = editor.locator(".secret-input input")
    secret.fill("local-secret-value-9876")
    f.check(w, secret.get_attribute("type") == "password", "keys are hidden while typed")
    editor.locator(".secret-input button").click()
    f.check(w, secret.get_attribute("type") == "text", "the eye shows the key")
    s.shot("keyring-new-key", whole=False)
    editor.locator("button", has_text="Add to keyring").click()
    page.wait_for_timeout(500)
    chooser = form.locator("button.choose-button[aria-label=Key]")
    f.check(w, "Local server" in chooser.inner_text(), "a new key goes in the keyring and is chosen")
    form.locator("button[title^=\"Don't use a key\"]").click()
    f.check(w, "No key" in chooser.inner_text(), "the X unlinks the key")
    chooser.click()
    names = page.locator(".search-pop li[role=option]").all_inner_texts()
    f.check(w, len(names) == 2, f"...which stays in the keyring ({names})")
    page.keyboard.press("Escape")
    form.locator("button", has_text="Cancel").click()
    page.wait_for_url("**/connections", timeout=5000)
    s.layout("keyring")
    s.no_errors("keyring")


ST_PRESET = {
    "temperature": 0.8, "openai_max_context": 12000, "openai_max_tokens": 400,
    "prompts": [
        {"identifier": "main", "name": "Main Prompt", "role": "system", "content": "You are {{char}}. Imported."},
        {"identifier": "chatHistory", "name": "Chat History", "marker": True},
        {"identifier": "jailbreak", "name": "Post-History Instructions", "role": "system", "content": "Be brief."},
    ],
    "prompt_order": [{"character_id": 100001, "order": [
        {"identifier": "main", "enabled": True}, {"identifier": "chatHistory", "enabled": True},
        {"identifier": "jailbreak", "enabled": True}]}],
}
ST_WORLD = {"entries": {
    "0": {"uid": 0, "key": ["harbor"], "keysecondary": [], "comment": "Harbor", "content": "Ships come and go.",
          "constant": False, "selective": True, "order": 100, "position": 0, "disable": False},
    "1": {"uid": 1, "key": ["bell"], "keysecondary": [], "comment": "Bell", "content": "The bell rings at dusk.",
          "constant": False, "selective": True, "order": 100, "position": 4, "depth": 1, "role": 0, "disable": False},
}}
ST_CHAT = "\n".join(json.dumps(x) for x in [
    {"user_name": "Mo", "character_name": "Aki", "create_date": "2024-03-01@10h00m00s", "chat_metadata": {}},
    {"name": "Aki", "is_user": False, "send_date": "March 1, 2024 10:00am", "mes": "Welcome back.",
     "swipes": ["Welcome back.", "Oh, it's you."], "swipe_id": 0},
    {"name": "Mo", "is_user": True, "send_date": "March 1, 2024 10:01am", "mes": "Tea, please."},
])


def check_importers(s, ids):
    print(f"- {s.name} SillyTavern importers")
    s.goto("/")
    page, f, w = s.page, s.failures, s.where("importers")
    page.wait_for_load_state("networkidle")
    req = s.context.request
    preset = req.post("/api/presets/import?filename=My%20ST%20preset.json", data=json.dumps(ST_PRESET),
                      headers={"content-type": "application/json"})
    p = preset.json() if preset.ok else {}
    kinds = [b["kind"] for b in p.get("blocks", [])]
    f.check(w, p.get("name") == "My ST preset" and kinds == ["main_prompt", "summary", "chat_history", "post_history"],
            f"a SillyTavern preset imports, named after its file ({p.get('name')}, {kinds})")
    if p:
        req.delete(f"/api/presets/{p['id']}")
    book = req.post("/api/lorebooks/import?filename=Harbor.json", data=json.dumps(ST_WORLD),
                    headers={"content-type": "application/json"})
    b = book.json() if book.ok else {}
    f.check(w, b.get("name") == "Harbor" and b.get("entries") == 2, f"World Info imports as a lorebook ({b})")
    if b:
        full = req.get(f"/api/lorebooks/{b['id']}").json()
        f.check(w, full["entries"][1]["content"].startswith("@@depth 1"), "an at-depth entry keeps its depth")
        req.delete(f"/api/lorebooks/{b['id']}")
    # A chat, from the chat list: it finds Aki by name.
    path = Path(tempfile.mkdtemp(prefix="shima-st-")) / "Aki - tea.jsonl"
    path.write_text(ST_CHAT, encoding="utf-8")
    page.wait_for_load_state("networkidle")
    page.locator("label", has_text="Import").locator("input[type=file]").set_input_files(str(path))
    page.wait_for_url("**/chat/**", timeout=5000)
    page.wait_for_selector("article.msg")
    msgs = page.locator("article.msg")
    f.check(w, msgs.count() == 2 and "Welcome back." in msgs.first.inner_text(), "a SillyTavern chat imports and opens")
    f.check(w, "Aki - tea" in page.locator(".chat-title").inner_text(), "named after its file")
    f.check(w, msgs.first.locator(".swipes").count() == 0 and msgs.first.evaluate("e => e.classList.contains('char')"),
            "its messages keep their authors")
    f.check(w, msgs.last.evaluate("e => e.classList.contains('user')") and "Mo" in msgs.last.locator(".name").inner_text(),
            "your messages are yours")
    s.no_errors("importers")


def check_lore_panel(s, ids):
    print(f"- {s.name} lore panel")
    s.goto(f"/chat/{ids['chat']}")
    page, f, w = s.page, s.failures, s.where("lore panel")
    button = page.locator(".chat-tools a", has_text="Details")
    button.click()
    panel = page.locator(".side-panel.open")
    # The lorebooks; the regexes are listed after them.
    books = panel.locator(".lore-picker")
    used = lambda: books.locator(".lore-pick input[type=checkbox]:checked").count()
    books.locator(".lore-pick", has_text="Willowmere").wait_for()
    texts = [t.replace("\n", " ") for t in books.locator(".lore-pick").all_inner_texts()]
    def row(name):
        return next((t for t in texts if name in t), "")
    f.check(w, "card" in row("card lorebook"), f"the card's own book, tagged as such ({texts})")
    f.check(w, "character" in row("World"), "a book linked to the character")
    f.check(w, "global" in row("Willowmere"), "a global book")
    f.check(w, not row("Old magic"), "books not in use aren't listed")
    at = lambda name: next((i for i, t in enumerate(texts) if name in t), -1)
    f.check(w, 0 <= at("Willowmere") < at("card lorebook") < at("World"), f"global first, then the character's ({texts})")
    f.check(w, books.locator(".lore-pick button[title=Remove]").count() == 0, "books from elsewhere can't be removed here")
    f.check(w, panel.locator("p.hint").count() == 0, "no explanation paragraph")
    # What overflows, and by how much; the Details page may already scroll.
    overflow = "p => Object.fromEntries([p, ...p.querySelectorAll('*')].filter(e => !e.closest('.search-pop') && e.scrollHeight > e.clientHeight + 1 && getComputedStyle(e).overflowY !== 'visible').map(e => [e.className, e.scrollHeight]))"
    before = panel.evaluate(overflow)
    books.locator("button", has_text="Add lorebook").click()
    found = panel.locator(".search-pop li[role=option]").all_inner_texts()
    # (Other checks, running meanwhile, may add books of their own.)
    in_use = ["Willowmere", "card lorebook", "World\n"]
    f.check(w, any("Old magic" in t for t in found) and not any(n in t + "\n" for t in found for n in in_use),
            f"the search offers only books not in use ({found})")
    pop = page.locator(".search-pop").bounding_box()
    vw, vh = page.viewport_size["width"], page.viewport_size["height"]
    f.check(w, pop and pop["x"] >= 0 and pop["x"] + pop["width"] <= vw and pop["y"] >= 0 and pop["y"] + pop["height"] <= vh,
            f"the search list fits on screen ({pop})")
    after = panel.evaluate(overflow)
    f.check(w, after == before, f"opening it doesn't make the panel scroll ({before} then {after})")
    panel.locator(".search-pop input").fill("magic")
    panel.locator(".search-pop input").press("Enter")
    page.wait_for_timeout(300)
    f.check(w, used() == 4, "adding one adds it to the chat")
    texts = [t.replace("\n", " ") for t in books.locator(".lore-pick").all_inner_texts()]
    f.check(w, "Old magic" in texts[-1], f"the chat's own books come last ({texts})")
    s.shot("lore-panel", whole=False)
    own = books.locator(".lore-pick", has_text="Old magic").locator("input[type=checkbox]")
    f.check(w, own.count() == 1 and own.is_checked(), "the chat's own books have a box too")
    own.uncheck()
    page.wait_for_timeout(300)
    f.check(w, used() == 3, "unticking one leaves it out")
    books.locator(".lore-pick", has_text="Old magic").locator("button[title=Remove]").click()
    page.wait_for_timeout(300)
    f.check(w, used() == 3, "and it can be removed")
    books.locator("button", has_text="Add lorebook").click()
    panel.locator(".search-pop input").fill("magic")
    panel.locator(".search-pop input").press("Enter")
    page.wait_for_timeout(300)
    f.check(w, used() == 4 and own.is_checked(), "added again, it's used again")
    f.check(w, books.locator(".lore-pick", has_text="Old magic").locator(".handle svg").count() == 1
            and books.locator(".lore-pick", has_text="Willowmere").locator(".handle").count() == 1
            and books.locator(".lore-pick", has_text="Willowmere").locator(".handle svg").count() == 0,
            "the chat's own books have a grip; books from elsewhere a space")
    books.locator(".lore-pick", has_text="Old magic").locator("button[title=Remove]").click()
    page.wait_for_timeout(300)
    # Books from elsewhere can be left out of the chat.
    prompt = lambda: json.dumps(s.context.request.post(f"/api/chats/{ids['chat']}/prompt", data={}).json())
    willow = books.locator(".lore-pick", has_text="Willowmere").locator("input[type=checkbox]")
    card = books.locator(".lore-pick", has_text="card lorebook").locator("input[type=checkbox]")
    f.check(w, willow.is_checked() and card.is_checked() and books.locator(".lore-pick", has_text="Old magic").count() == 0,
            "books from elsewhere have a box, ticked")
    before = prompt()
    willow.uncheck()
    card.uncheck()
    page.wait_for_timeout(300)
    after = prompt()
    f.check(w, "Willowmere is a quiet village" in before and "Willowmere is a quiet village" not in after,
            "unticking a global book leaves it out of the chat")
    # Each book opens its editor, and Back comes back here.
    books.locator(".lore-pick a", has_text="card lorebook").click()
    f.check(w, appears(panel.locator(".lorebook-editor")), "a book in the list opens its editor")
    panel.locator(".lorebook-editor .page-head a[title=Back]").click()
    f.check(w, appears(books.locator(".lore-pick", has_text="Willowmere")), "and Back comes back to the list")
    page.reload()
    card.wait_for()
    f.check(w, not card.is_checked() and not willow.is_checked(), "and the card's own; the chat keeps it")
    f.check(w, used() == 1, f"one book left in use ({used()})")
    s.shot("lore-panel-off", whole=False)
    willow.check()
    card.check()
    page.wait_for_timeout(300)
    f.check(w, "Willowmere is a quiet village" in prompt() and used() == 3, "and ticking brings them back")
    s.layout("lore panel")
    s.no_errors("lore panel")


def check_side_panel(s, ids):
    print(f"- {s.name} pages beside a chat")
    page, f, w = s.page, s.failures, s.where("side panel")
    phone = page.viewport_size["width"] <= ONE_COLUMN
    chat = f"/chat/{ids['chat']}"
    s.goto(chat)
    panel = page.locator(".side-panel.open")
    f.check(w, panel.count() == 0, "no panel while just chatting")
    # A mark on the chat, to see it's the same one (not rebuilt) later.
    page.evaluate("""() => { const m = document.querySelector('.messages'); m.dataset.mark = 'kept';
        m.scrollTop = Math.max(0, m.scrollHeight - m.clientHeight - 120); window.__top = m.scrollTop; }""")
    kept = lambda: page.evaluate("() => document.querySelector('.messages')?.dataset.mark === 'kept'")
    same_scroll = lambda: page.evaluate("() => Math.abs(document.querySelector('.messages').scrollTop - window.__top) <= 2")

    # The preset in use, from the chat's tools.
    page.locator(".chat-tools a", has_text="Preset").click()
    page.wait_for_url(f"**{chat}/presets/*", timeout=5000)
    panel.locator(".preset-layout").wait_for()
    f.check(w, kept(), "opening a page keeps the chat as it was")
    if phone:
        box = panel.bounding_box()
        f.check(w, box and box["x"] == 0 and box["width"] == page.viewport_size["width"], f"on a phone it's a sheet over the chat ({box})")
    else:
        chat_box, box = page.locator(".chat").bounding_box(), panel.bounding_box()
        f.check(w, chat_box and box and chat_box["x"] + chat_box["width"] <= box["x"] + 1, "the panel is beside the chat")
    s.shot("panel-preset", whole=False)
    # Opened as if from the presets list: Back goes there, then to the chat.
    panel.locator(".page-head a[title=Back]").click()
    page.wait_for_url(f"**{chat}/presets", timeout=5000)
    f.check(w, appears(panel.locator("a.grow").first), "Back from the chat's preset goes to the presets list, in the panel")
    panel.locator("a.grow").first.click()
    page.wait_for_url(f"**{chat}/presets/*", timeout=5000)
    f.check(w, kept(), "links inside the panel stay in it")
    panel.locator(".page-head a[title=Back]").click()
    page.wait_for_url(f"**{chat}/presets", timeout=5000)
    f.check(w, True, "Back from a preset opened from the list goes to the list, still in the panel")
    page.go_forward()
    page.wait_for_url(f"**{chat}/presets/*", timeout=5000)
    page.go_back()
    page.wait_for_url(f"**{chat}/presets", timeout=5000)
    page.go_back()
    page.wait_for_url(f"**{chat}", timeout=5000)
    page.wait_for_timeout(200)
    f.check(w, panel.count() == 0 and kept(), "browser back steps back through the panel, then closes it")
    f.check(w, same_scroll(), "and the chat is where it was")

    # The sidebar's Settings opens beside the chat; its links stay there.
    pick_section(page, "Settings")
    page.wait_for_url(f"**{chat}/settings", timeout=5000)
    panel.locator("a", has_text="Edit connections").click()
    page.wait_for_url(f"**{chat}/connections", timeout=5000)
    f.check(w, kept(), "Settings and its links open in the panel")
    panel.locator("a.panel-close").click()
    page.wait_for_url(f"**{chat}", timeout=5000)
    page.wait_for_timeout(200)
    f.check(w, panel.count() == 0 and kept() and same_scroll(), "the close button closes it, the chat unchanged")

    # The character, and the prompt; a tool that's open closes it.
    page.locator(".chat-tools a", has_text="Character").click()
    page.wait_for_url(f"**{chat}/characters/{ids['aki']}?tab=card", timeout=5000)
    panel.locator(".page-head").wait_for()
    f.check(w, page.locator(".chat-tools a.active", has_text="Character").count() == 1, "the open page's tool is marked")
    panel.locator(".page-head a[title=Back]").first.click()
    page.wait_for_url(f"**{chat}/characters", timeout=5000)
    f.check(w, True, "Back from the chat's character goes to the characters list")
    # It opens on the tab last opened beside a chat.
    def character_tab(tab):
        page.wait_for_url(f"**{chat}/characters/{ids['aki']}?tab={tab}", timeout=5000)
    panel.locator("a.panel-close").click()
    page.wait_for_url(f"**{chat}", timeout=5000)
    page.locator(".chat-tools a", has_text="Character").click()
    character_tab("card")
    panel.locator("[role=tab]", has_text="Settings").click()
    character_tab("settings")
    panel.locator("a.panel-close").click()
    page.wait_for_url(f"**{chat}", timeout=5000)
    page.locator(".chat-tools a", has_text="Character").click()
    character_tab("settings")
    f.check(w, True, "Character opens on the tab last opened beside a chat")
    panel.locator("[role=tab]", has_text="Card").click()
    character_tab("card")
    panel.locator("a.panel-close").click()
    page.wait_for_url(f"**{chat}", timeout=5000)
    page.locator(".chat-tools a", has_text="Prompt").click()
    page.wait_for_url(f"**{chat}/prompt", timeout=5000)
    panel.locator(".inspector").wait_for()
    f.check(w, panel.locator(".inspector").count() == 1, "the prompt shows in the panel")
    if not phone:
        page.locator(".chat-tools a", has_text="Prompt").click()
        page.wait_for_url(f"**{chat}", timeout=5000)
        f.check(w, panel.count() == 0, "its tool again closes the panel")

    # Reloading a panel's address opens the same.
    s.goto(f"{chat}/lorebooks/{ids['world']}")
    f.check(w, panel.locator(".lorebook-editor").count() == 1 and page.locator(".chat .messages").count() == 1,
            "a panel's address opens the chat with it")

    if not phone:
        handle = page.locator(".panel-resize").bounding_box()
        before = panel.bounding_box()["width"]
        page.mouse.move(handle["x"] + 4, handle["y"] + 200)
        page.mouse.down()
        page.mouse.move(handle["x"] - 116, handle["y"] + 200, steps=5)
        page.mouse.up()
        after = panel.bounding_box()["width"]
        f.check(w, abs(after - before - 120) <= 4, f"the panel's width is dragged from its edge ({before} → {after})")
        s.goto(f"{chat}/settings")
        f.check(w, abs(panel.bounding_box()["width"] - after) <= 2, "and remembered")
        page.evaluate("() => localStorage.removeItem('shima.panel-width')")
    # Every section opens beside the chat; Chats shows this
    # character's.
    if phone:
        panel.locator("a.panel-close").click()
        page.wait_for_url(f"**{chat}", timeout=5000)
    pick_section(page, "Chats")
    page.wait_for_url(f"**{chat}/chats?character={ids['aki']}", timeout=5000)
    panel.locator(".list-item").first.wait_for()
    f.check(w, page.locator(".chat .messages").count() == 1, "Chats opens beside the chat, filtered to its character")
    f.check(w, panel.locator("button", has_text="Only Aki").count() == 0, "no “Only Aki” while showing Aki's")
    panel.locator("button[title='Show all chats']").click()
    page.wait_for_url(f"**{chat}/chats", timeout=5000)
    f.check(w, panel.locator("button[title='Show all chats']").count() == 0, "a button clears the filter")
    panel.locator("button", has_text="Only Aki").click()
    page.wait_for_url(f"**{chat}/chats?character={ids['aki']}", timeout=5000)
    f.check(w, True, "and another filters to the chat's character")
    if phone:
        panel.locator("a.panel-close").click()
        page.wait_for_url(f"**{chat}", timeout=5000)
    pick_section(page, "Characters")
    page.wait_for_url(f"**{chat}/characters", timeout=5000)
    panel.locator(".grid .tile").first.wait_for()
    f.check(w, page.locator(".chat .messages").count() == 1, "and Characters")
    # Closing the chat: its panel becomes the page; with none, the chats list.
    if phone:
        panel.locator("a.panel-close").click()
        page.wait_for_url(f"**{chat}", timeout=5000)
        s.goto(f"{chat}/settings")
        panel.locator(".page-head").wait_for()
        page.evaluate("() => document.querySelector('.chat-head a.chat-close').click()")
    else:
        page.locator(".chat-head a.chat-close").click()
    page.wait_for_function("location.pathname === (window.innerWidth <= " + str(ONE_COLUMN) + " ? '/settings' : '/characters')", timeout=5000)
    page.wait_for_selector(".page-head")
    f.check(w, page.locator(".chat-head").count() == 0, "closing the chat leaves its panel's page as the page")
    s.goto(chat)
    page.locator(".chat-head a.chat-close").click()
    page.wait_for_function("location.pathname === '/'", timeout=5000)
    f.check(w, True, "with no panel, closing goes to the chats list")
    s.layout("side panel")
    s.no_errors("side panel")


def check_scroll_kept(s, ids):
    """Back from a character's lorebook finds the character page scrolled
    as it was: in a chat's panel, and on its own (browser back or Back)."""
    print(f"- {s.name} scroll kept")
    page, f, w = s.page, s.failures, s.where("scroll kept")
    def top(sel):
        return page.evaluate(f"document.querySelector('{sel}').scrollTop")
    def round_trip(scope, scroller, back):
        link = page.locator(f"{scope} .card-lorebook a.grow")
        link.scroll_into_view_if_needed()
        page.wait_for_timeout(300)
        before = top(scroller)
        link.click()
        page.wait_for_selector(".lorebook-editor")
        back()
        page.wait_for_selector(f"{scope} .card-lorebook")
        page.wait_for_timeout(500)
        return before, top(scroller)
    s.goto(f"/chat/{ids['chat']}/characters/{ids['aki']}?tab=card")
    page.wait_for_selector(".side-panel .card-lorebook")
    before, after = round_trip(".side-panel", ".side-panel .panel-body",
                               lambda: page.locator(".lorebook-editor .page-head a[title=Back]").click())
    f.check(w, before > 0 and abs(after - before) <= 2, f"in a chat's panel ({before} -> {after})")
    s.goto(f"/characters/{ids['aki']}?tab=card")
    page.wait_for_selector(".card-lorebook")
    before, after = round_trip("", ".page", page.go_back)
    f.check(w, before > 0 and abs(after - before) <= 2, f"with the browser's back ({before} -> {after})")
    before, after = round_trip("", ".page", lambda: page.locator(".lorebook-editor .page-head a[title=Back]").click())
    f.check(w, before > 0 and abs(after - before) <= 2, f"with Back ({before} -> {after})")
    s.no_errors("scroll kept")


def check_character_browsing(s, ids):
    print(f"- {s.name} browsing characters")
    page, f, w = s.page, s.failures, s.where("browsing")
    phone = page.viewport_size["width"] <= ONE_COLUMN
    api = s.context.request
    brannoch = next(c["id"] for c in api.get("/api/characters").json() if c["name"].startswith("Brannoch"))
    s.goto("/characters")
    search = page.locator(".characters input.search")
    hub = page.locator(".characters-hub")
    # Each picture fills its tile, from the start (not only once hovered).
    def tiles_fit(when):
        page.mouse.move(0, 0)
        page.wait_for_timeout(100)
        off = page.evaluate("""() => [...document.querySelectorAll('.grid .tile')].map(t =>
            Math.abs(t.querySelector('.avatar').getBoundingClientRect().width - t.getBoundingClientRect().width))
            .filter(d => d > 1)""")
        f.check(w, not off, f"pictures fill their tiles {when} ({off})")
    page.locator(".grid .tile").first.wait_for()
    tiles_fit("when the list opens")
    page.locator("body").click(position={"x": 5, "y": 300})
    page.keyboard.press("/")
    f.check(w, search.evaluate("e => e === document.activeElement"), "“/” goes to the search")
    page.keyboard.type("ak")
    page.wait_for_function("new URLSearchParams(location.search).get('q') === 'ak'", timeout=5000)
    f.check(w, [t.get_attribute("title") for t in page.locator(".grid .tile").all()] == ["Aki"], "the search filters, and is kept in the address")
    page.keyboard.press("ArrowDown")
    f.check(w, page.evaluate("document.activeElement?.classList.contains('tile')"), "Down goes from the search to the characters")
    page.keyboard.press("Enter")
    page.wait_for_function(f"new URLSearchParams(location.search).get('c') === '{ids['aki']}'", timeout=5000)
    hub.locator(".character-head").wait_for()
    f.check(w, "Aki" in hub.locator("h1").inner_text(), "Enter opens the character")
    f.check(w, not page.locator(".characters-list").is_visible() and not search.is_visible(), "it takes the list's place")
    s.shot("characters-open", whole=False)

    # Open its latest chat, come back: the search and the character are kept.
    latest = max((c for c in api.get("/api/chats").json() if ids["aki"] in [m["character_id"] for m in c["cast"]]), key=lambda c: c["updated_at"])
    first = hub.locator(".list-item").first.get_attribute("href")
    f.check(w, latest["id"] in first, f"its chats come first, the latest at the top ({first!r}, {latest['id']!r})")
    f.check(w, hub.locator(".character-head a", has_text="Resume").count() == 0, "no Resume button")
    hub.locator(".list-item").first.click()
    page.wait_for_url(f"**/chat/{latest['id']}**", timeout=5000)
    page.wait_for_selector(".chat-head")
    if phone:  # the chat on its own: a panel would cover it
        f.check(w, page.locator(".side-panel.open").count() == 0, "on a phone a chat opens on its own")
        page.go_back()
    else:
        f.check(w, appears(page.locator(".side-panel.open .character-hub h1", has_text="Aki")),
                "the page a chat was opened from stays beside it")
        page.locator(".chat-head a.chat-close").click()
    hub.locator(".character-head").wait_for()
    f.check(w, search.input_value() == "ak" and "Aki" in hub.locator("h1").inner_text(),
            "closing the chat (back, on a phone) returns to the same search and character")

    # Another character: the tab open stays open.
    hub.locator(".tabs .tab", has_text="Card").click()
    hub.locator(".page-head a[title=Back]").click()
    search.wait_for()
    f.check(w, search.input_value() == "ak", "back returns to the list, searched as it was")
    tiles_fit("coming back to the list")
    search.fill("bran")
    page.wait_for_function("new URLSearchParams(location.search).get('q') === 'bran'", timeout=5000)
    page.locator(".grid .tile").first.click()
    page.wait_for_function(f"new URLSearchParams(location.search).get('c') === '{brannoch}'", timeout=5000)
    hub.locator("h1", has_text="Brannoch").wait_for()
    f.check(w, hub.locator(".tab.active").inner_text().strip() == "Card", "the next character opens on the same tab")
    # The card's lorebook, and back: the same tab, scrolled as it was.
    f.check(w, hub.locator(".tabs + .autosave, .tabs ~ .autosave").count() >= 1 and page.locator(".page-head .autosave").count() == 0,
            "the save state sits under the tabs, not in the header")
    link = hub.locator(".card-lorebook a.button")
    link.scroll_into_view_if_needed()
    page.wait_for_timeout(200)
    top = page.evaluate("document.querySelector('.page').scrollTop")
    tops = []
    for _ in range(3):  # every time, not just once
        link.click()
        page.wait_for_selector(".lorebook-editor")
        page.locator(".lorebook-editor .page-head a[title=Back]").click()
        hub.locator(".character-head").wait_for()
        page.wait_for_timeout(300)
        tops.append(page.evaluate("document.querySelector('.page').scrollTop"))
    f.check(w, hub.locator(".tab.active").inner_text().strip() == "Card" and top > 0 and all(abs(t - top) <= 2 for t in tops),
            f"back from the card's lorebook returns to the same tab and scroll ({top} -> {tops})")

    if not phone:
        hub.locator(".page-head a[title=Back]").click()
        search.fill("")
        page.wait_for_function("!new URLSearchParams(location.search).get('q')", timeout=5000)
        page.locator(".grid .tile").first.focus()
        page.keyboard.press("ArrowRight")
        f.check(w, page.evaluate("[...document.querySelectorAll('.grid .tile')].indexOf(document.activeElement)") == 1,
                "arrow keys move through the characters")
    s.layout("browsing")
    s.no_errors("browsing")


def pick_section(page, label):
    """Pick a section in the sidebar; on a phone, from its drawer."""
    if page.viewport_size["width"] <= PHONE_BAR:
        page.locator(".phone-bar button[aria-label=Sections]").click()
    page.locator(f".sidebar a[title='{label}']").click()


def check_sidebar(s, ids):
    print(f"- {s.name} sidebar")
    page, f, w = s.page, s.failures, s.where("sidebar")
    phone = page.viewport_size["width"] <= PHONE_BAR
    s.goto("/")
    side = page.locator("nav.sidebar")
    labels = [a.get_attribute("title") for a in side.locator("a[title]").all()]
    f.check(w, labels == ["Chats", "Characters", "Personas", "Lorebooks", "Connections", "Presets", "Regexes", "Logs", "Themes", "Layouts", "Settings"],
            f"every section is listed, in order ({labels})")
    marked = lambda: side.locator("a[aria-current=page]").get_attribute("title")
    paths = {"Characters": "/characters", "Personas": "/personas", "Lorebooks": "/lorebooks",
             "Connections": "/connections", "Presets": "/presets", "Regexes": "/regexes", "Themes": "/themes", "Layouts": "/layouts", "Settings": "/settings",
             "Chats": "/"}
    for label, path in paths.items():
        pick_section(page, label)
        page.wait_for_url(f"**{path}", timeout=5000)
        page.locator(".page-head").first.wait_for()
        f.check(w, marked() == label, f"{label} opens its page and is marked")
        if phone:
            page.wait_for_timeout(250)
            f.check(w, not side.is_visible() or side.bounding_box()["x"] + side.bounding_box()["width"] <= 1,
                    f"picking {label} closes the drawer")
    # Back: a section's own page has none, unless it's part of another.
    for path in ["/connections", "/personas", "/presets"]:
        s.goto(path)
        f.check(w, page.locator(".page-head a[title=Back]").count() == 0, f"{path} has no Back")
    s.goto("/keys")
    f.check(w, page.locator(".page-head a[title=Back]").get_attribute("href") == "/connections" and marked() == "Connections",
            "Keys goes back to Connections, which is marked")
    s.goto(f"/presets/{ids['preset']}")
    f.check(w, page.locator(".page-head a[title=Back]").get_attribute("href") == "/presets", "a preset goes back to Presets")
    # A chat is in no section; with the chats list beside it, Chats is.
    s.goto(f"/chat/{ids['chat']}")
    page.locator(".chat-head").wait_for()
    f.check(w, side.locator("a[aria-current=page]").count() == 0, "with a chat open, nothing is marked")
    s.goto(f"/chat/{ids['chat']}/chats")
    page.locator(".side-panel.open").wait_for(timeout=5000)
    f.check(w, marked() == "Chats", "with the chats list beside it, Chats is")
    s.goto(f"/presets/{ids['preset']}")

    if phone:
        f.check(w, page.locator(".phone-title").inner_text() == "Presets", "the phone bar names the section")
        page.locator(".phone-bar button[aria-label=Sections]").click()
        page.wait_for_timeout(250)
        f.check(w, side.bounding_box()["x"] >= -1, "the menu opens the drawer")
        s.shot("sidebar-drawer", whole=False)
        page.mouse.click(380, 400)  # the backdrop, right of the drawer
        page.wait_for_timeout(250)
        f.check(w, not side.is_visible(), "the backdrop closes it")
        page.locator(".phone-bar button[aria-label=Sections]").click()
        page.keyboard.press("Escape")
        page.wait_for_timeout(250)
        f.check(w, not side.is_visible(), "and so does Esc")
        return

    wide = side.bounding_box()["width"]
    page.locator(".sidebar-toggle").click()
    page.wait_for_timeout(350)  # it narrows smoothly
    narrow = side.bounding_box()["width"]
    f.check(w, narrow < 70 < wide and side.locator(".label").first.is_hidden(), f"collapsing leaves icons ({wide} → {narrow})")
    f.check(w, side.locator(".brand .mark").is_visible(), "and the mark")
    f.check(w, side.locator(".brand").evaluate("e => e.closest('a') === null"), "which isn't a link: a stray click doesn't leave the chat")
    f.check(w, page.evaluate("() => document.querySelector('link[rel=icon]').href").startswith("data:image/svg+xml"),
            "the page's icon is in the theme's colors")
    s.shot("sidebar-collapsed", whole=False)
    s.goto(f"/chat/{ids['chat']}")
    f.check(w, side.bounding_box()["width"] < 70, "and is remembered")
    page.locator(".sidebar-toggle").click()
    f.check(w, page.evaluate("() => localStorage.getItem('shima.sidebar-collapsed')") == "0", "expanding is remembered too")
    f.check(w, side.locator("a[aria-current=page]").count() == 0, "a chat alone marks nothing")
    page.evaluate("() => document.querySelector('.messages').dataset.mark = 'kept'")
    pick_section(page, "Presets")
    page.wait_for_url(f"**/chat/{ids['chat']}/presets", timeout=5000)
    f.check(w, page.evaluate("() => document.querySelector('.messages')?.dataset.mark === 'kept'") and marked() == "Presets",
            "with a chat open, a section opens beside it and is marked")
    s.shot("sidebar-chat-panel", whole=False)


def check_regexes(s, ids):
    print(f"- {s.name} regexes")
    page, f, w = s.page, s.failures, s.where("regexes")
    api = s.context.request
    # A character of its own, so nothing else sees its regex.
    rex = api.post("/api/characters", data={"name": "Rex", "first_mes": "*waves* Hello."}).json()["summary"]["id"]
    chat = api.post("/api/chats", data={"characters": [rex]}).json()["id"]

    s.goto("/regexes")
    f.check(w, "SillyTavern" not in page.locator(".page").inner_text(), "the list doesn't advertise SillyTavern's format")
    page.locator("button", has_text="New regex").click()
    page.wait_for_url("**/regexes/*", timeout=5000)
    rid = page.url.rsplit("/", 1)[1]
    page.locator("input[aria-label='Regex name']").fill("Actions")
    field = lambda label: page.locator(".field", has=page.locator(".field-label", has_text=label))
    pattern = field("Pattern").locator("input")
    flags = field("Pattern").locator(".affix").last
    pattern.fill("/\\*(.+?)\\*/i")
    f.check(w, pattern.input_value() == "\\*(.+?)\\*", f"a /pattern/flags paste is split ({pattern.input_value()})")
    every = page.locator("label", has_text="Every match").locator("input")
    f.check(w, page.locator("label", has_text="Ignore case").locator("input").is_checked() and not every.is_checked()
            and flags.inner_text() == "/i", f"...and its flags ticked, and shown after it ({flags.inner_text()})")
    every.check()
    f.check(w, flags.inner_text() == "/gi", f"the flags shown follow the boxes ({flags.inner_text()})")
    f.check(w, page.locator("label", has_text="at each line").locator("code").count() == 2, "regex characters are code")
    # Only the box and its text toggle it, not the space beside them.
    label = page.locator("label.inline", has_text="Fill in macros")
    box = label.bounding_box()
    page.mouse.click(box["x"] + box["width"] + 30, box["y"] + box["height"] / 2)
    f.check(w, not label.locator("input").is_checked() and box["width"] < 300, f"a click beside a box doesn't toggle it ({box['width']:.0f}px)")
    # The pattern's slashes and flags are part of its box, not its (i).
    field("Pattern").locator(".affix").last.click()
    f.check(w, page.locator(".modal").count() == 0 and pattern.evaluate("e => e === document.activeElement"),
            "clicking the flags goes to the pattern, not its explanation")
    field("Replacement").locator("textarea").fill("[$1]")
    field("Text").locator("textarea").fill("*waves* and *smiles*")
    f.check(w, appears(page.locator(".regex-result", has_text="[waves] and [smiles]")), "trying it shows the result")
    pattern.fill("(")
    f.check(w, appears(page.locator(".regex-error")), "a broken pattern says why")
    pattern.fill("\\*(.+?)\\*")
    f.check(w, page.locator(".regex-error").count() == 0, "...until it's fixed")
    seen = page.locator("label", has_text="What you see in the chat").locator("input")
    seen.uncheck()
    f.check(w, appears(page.locator(".warn-text", has_text="changes nothing")), "a regex that changes nothing says so")
    seen.check()
    themselves = page.locator("label", has_text="Change the messages themselves").locator("input")
    shown_or_sent = page.locator("label", has_text="Change how messages are shown or sent").locator("input")
    themselves.check()
    edited = page.locator("label", has_text="Also when a message is edited").locator("input")
    f.check(w, appears(edited), "changing messages offers edits too")
    edited.check()
    shown_or_sent.check()
    f.check(w, appears(seen) and seen.is_checked(), "switching back keeps what was ticked")
    themselves.check()
    f.check(w, appears(edited) and edited.is_checked(), "...both ways")
    shown_or_sent.check()
    s.shot("regex-editor")
    wait_saved(page)
    saved = api.get(f"/api/regexes/{rid}").json()
    f.check(w, saved["name"] == "Actions" and saved["replacement"] == "[$1]" and saved["flags"]["all"]
            and saved["mode"] == {"kind": "ephemeral", "display": True, "prompt": False, "on_edit": True}, f"it's saved ({saved})")
    exported = api.get(f"/api/regexes/{rid}/export").json()
    f.check(w, exported["findRegex"] == "/\\*(.+?)\\*/gi" and exported["markdownOnly"], f"it exports as SillyTavern's ({exported})")

    # A second one, to put in order.
    idle = api.post("/api/regexes/import", data={"scriptName": "Never", "findRegex": "zq-never-zq", "replaceString": "",
                                                 "placement": [2], "markdownOnly": True}).json()[0]["id"]

    # Used with the character, its chats show it; switched off there, they don't.
    s.goto(f"/characters/{rex}?tab=settings")
    regexes = page.locator("section", has=page.locator("h2", has_text="Regexes"))
    for name in ["Actions", "Never"]:
        regexes.locator("button", has_text="Add regex").click()
        option = regexes.locator(".combobox-list [role=option]", has_text=name).first
        title = option.locator(".option-text .clamp").first
        f.check(w, title.inner_text() == name and title.evaluate("e => e.scrollWidth <= e.clientWidth"),
                f"each regex on offer shows its whole name ({name})")
        if name == "Actions":
            s.shot("regex-picker", whole=False)
        option.click()
        f.check(w, appears(regexes.locator(".lore-pick", has_text=name)), f"a regex is added to a character ({name})")
    # Dragged by its grip, the second goes first.
    order = lambda: [u["id"] for u in api.get(f"/api/characters/{rex}").json()["regexes"]]
    grip = regexes.locator(".lore-pick", has_text="Never").locator(".handle")
    first = regexes.locator(".lore-pick", has_text="Actions").bounding_box()
    g = grip.bounding_box()
    page.mouse.move(g["x"] + g["width"] / 2, g["y"] + g["height"] / 2)
    page.mouse.down()
    page.mouse.move(g["x"] + g["width"] / 2, first["y"] + 4, steps=8)
    names = lambda: [t.split("·")[0].strip() for t in regexes.locator(".lore-pick").all_text_contents()]
    f.check(w, page.locator(".drag-ghost", has_text="Never").count() == 1
            and regexes.locator(".lore-pick.moving", has_text="Never").count() == 1 and names()[0] == "Never",
            f"a dragged row floats along, leaving a gap where it would land ({names()})")
    ghost, row = page.locator(".drag-ghost").bounding_box(), regexes.locator(".lore-pick", has_text="Actions").bounding_box()
    f.check(w, abs(ghost["height"] - row["height"]) < 4, f"the floating copy looks like the row ({ghost['height']:.0f}px vs {row['height']:.0f}px)")
    s.shot("list-dragging", whole=False)
    page.mouse.up()
    f.check(w, page.locator(".drag-ghost").count() == 0 and names() == ["Never", "Actions"],
            f"let go, it stays where it was dropped ({names()})")
    page.wait_for_function(f"fetch('/api/characters/{rex}').then(r => r.json()).then(c => c.regexes[0]?.id === '{idle}')", timeout=5000)
    f.check(w, order() == [idle, rid], f"regexes are reordered by dragging ({order()})")
    # Back from a regex opened here comes back here.
    regexes.locator(".lore-pick a", has_text="Actions").click()
    page.wait_for_url(f"**/regexes/{rid}", timeout=5000)
    page.locator(".page-head a[title=Back]").click()
    page.wait_for_url(f"**/characters/{rex}?tab=settings", timeout=5000)
    f.check(w, True, "Back goes back to where the regex was opened from")
    greeting = lambda: page.locator(".msg .text").first.inner_text()
    go(page, f"/chat/{chat}")
    page.locator(".msg .text").first.wait_for()
    f.check(w, appears(page.locator(".msg .text", has_text="[waves] Hello.")), f"the chat shows it changed ({greeting()})")
    s.shot("regex-chat", whole=False)
    page.locator(".chat-tools a", has_text="Details").click()
    listed = page.locator(".side-panel.open .chat-regexes .lore-pick")
    listed.first.wait_for()
    rows = [t.replace("\n", " ") for t in listed.all_inner_texts()]
    f.check(w, len(rows) == 2 and "Never" in rows[0] and "Actions" in rows[1] and all("character" in r for r in rows)
            and listed.locator("input, .handle, button").count() == 0,
            f"the chat's details list its regexes in order, with where they're from, to read only ({rows})")
    stored = api.get(f"/api/chats/{chat}/regexes").json()
    f.check(w, len(stored["scripts"]) == 2, "the chat's regexes are listed")
    go(page, f"/characters/{rex}?tab=settings")
    regexes.locator(".lore-pick", has_text="Actions").locator("input[type=checkbox]").uncheck()
    page.wait_for_function(f"fetch('/api/characters/{rex}').then(r => r.json()).then(c => c.regexes.some(u => u.id === '{rid}' && !u.enabled))", timeout=5000)
    go(page, f"/chat/{chat}")
    page.locator(".msg .text").first.wait_for()
    page.wait_for_timeout(300)
    f.check(w, "[waves]" not in greeting(), f"...and not when it's switched off ({greeting()})")

    # Used in every chat from the list, and tagged so. ("Never" changes
    # nothing, so other checks running meanwhile don't see it.)
    s.goto("/regexes")
    never = page.locator(".list-item", has_text="Never")
    globals_ = lambda: [u["id"] for u in api.get("/api/settings").json()["regexes"]]
    never.locator("button", has_text="Add to global").click()
    f.check(w, appears(never.locator(".tag", has_text="global")) and appears(never.locator("button", has_text="Remove from global")),
            "a regex can be made global from the list, and is tagged so")
    page.wait_for_function(f"fetch('/api/settings').then(r => r.json()).then(s => s.regexes.some(u => u.id === '{idle}'))", timeout=5000)
    never.locator("button", has_text="Remove from global").click()
    f.check(w, appears(never.locator("button", has_text="Add to global")) and never.locator(".tag", has_text="global").count() == 0,
            "...and stop being global")
    page.wait_for_function(f"fetch('/api/settings').then(r => r.json()).then(s => !s.regexes.some(u => u.id === '{idle}'))", timeout=5000)
    f.check(w, idle not in globals_(), "the settings follow")

    # Deleted from its editor, opened from the list: back to the list.
    s.goto("/regexes")
    page.locator(".list-item a", has_text="Never").click()
    page.wait_for_url(f"**/regexes/{idle}", timeout=5000)
    page.locator("button", has_text="Delete").click()
    answer(page)
    page.wait_for_url("**/regexes", timeout=5000)
    f.check(w, appears(page.locator(".list-item", has_text="Actions")) and page.locator(".list-item", has_text="Never").count() == 0,
            "a regex deleted from its editor is gone, and you're back at the list")

    # SillyTavern's files import, a list at once.
    st = [{"scriptName": "Tidy", "findRegex": "/ +/g", "replaceString": " ", "placement": [2], "markdownOnly": False,
           "promptOnly": False, "runOnEdit": True},
          {"scriptName": "Hide OOC", "findRegex": "/\\(OOC:.*?\\)/g", "replaceString": "", "placement": [1, 2],
           "markdownOnly": True, "promptOnly": True}]
    page.locator("input[type=file]").set_input_files(files=[
        {"name": "regexes.json", "mimeType": "application/json", "buffer": json.dumps(st).encode()}])
    f.check(w, "Imported 2" in answer(page), "importing several says how many")
    for name, what in [("Tidy", "Changes messages"), ("Hide OOC", "Changes what's shown and sent")]:
        f.check(w, appears(page.locator(".list-item", has_text=name).locator(".muted", has_text=what)), f"{name} is imported: {what}")
    s.shot("regexes")


def check_recent(s, ids):
    print(f"- {s.name} latest used first")
    page, f, w = s.page, s.failures, s.where("recent")
    api = s.context.request
    # Made now, so used last: listed before older ones (by name they'd be last).
    key = api.post("/api/keys", data={"name": "Zed", "value": "zed-secret-9999"}).json()
    book = api.post("/api/lorebooks", data={"name": "Zzz notes"}).json()
    preset = api.post("/api/presets", data={"name": "Zeta", "blocks": [], "id": "00000000-0000-0000-0000-000000000000"}).json()

    s.goto("/keys")
    appears(page.locator(".key-row", has_text="Zed"))
    f.check(w, "Zed" in page.locator(".key-row").first.inner_text(), "a new key comes first")

    s.goto("/lorebooks")
    appears(page.locator(".list-item", has_text="Zzz notes"))
    f.check(w, "Zzz notes" in page.locator(".list-item").first.inner_text(), "a new lorebook comes first")

    s.goto("/presets")
    appears(page.locator(".list-item", has_text="Zeta"))
    rows = [r.inner_text() for r in page.locator(".list-item").all()]
    f.check(w, len(rows) >= 2 and "Default" in rows[0] and "Zeta" in rows[1],
            f"the default preset first, then the latest used ({[r.splitlines()[0] for r in rows]})")

    s.goto("/connections")
    cards = page.locator("article.card")
    appears(cards.first.locator(".tag.accent"))
    f.check(w, "Mock" in cards.first.inner_text(), "the connection set comes first")
    page.locator("article.card", has_text="Claude").locator("button", has_text="Make default").click()
    page.wait_for_function("document.querySelector('article.card')?.innerText.includes('Claude')", timeout=5000)
    f.check(w, "Claude" in cards.first.inner_text(), "and moves there when another is set")
    page.locator("article.card", has_text="Mock").locator("button", has_text="Make default").click()
    page.wait_for_function("document.querySelector('article.card')?.innerText.includes('Mock')", timeout=5000)

    # A new persona goes right after the default, at once.
    s.goto("/personas")
    before = page.locator("li.persona").count()
    page.locator(".page-head button", has_text="New persona").click()
    page.locator("li.persona").nth(before).wait_for()
    second = page.locator("li.persona").nth(1)
    f.check(w, page.locator("li.persona").first.evaluate("e => e.classList.contains('active')")
            and second.evaluate("e => e.classList.contains('open')"),
            "a new persona comes right after the default one")
    wait_saved(page)
    second.locator("button[title='Delete this persona']").click()
    answer(page)
    wait_saved(page)

    # Pickers list the same way.
    s.goto("/settings")
    page.locator("button", has_text="Add lorebook").click()
    first = page.locator(".search-pop li[role=option]").first
    appears(first)
    f.check(w, "Zzz notes" in first.inner_text(), "pickers put the latest used first too")
    page.keyboard.press("Escape")

    api.delete(f"/api/keys/{key['id']}")
    api.delete(f"/api/lorebooks/{book['id']}")
    api.delete(f"/api/presets/{preset['id']}")
    s.no_errors("recent")


def send(page, text, timeout=20_000):
    """Sends a message and waits for the reply to be written and saved.

    Waiting for the send button alone isn't enough: it's still there in the
    moment before the reply starts."""
    count = page.locator("article.msg").count()
    page.locator(".composer textarea").fill(text)
    page.locator(".composer button[type=submit]").click()
    page.wait_for_function(
        "n => document.querySelectorAll('article.msg').length === n && !document.querySelector('.msg.streaming')",
        arg=count + 2, timeout=timeout)
    page.wait_for_selector(".composer button[type=submit]", timeout=timeout)


def send_menu(page, item):
    """Pick one of the other ways to send, from the menu beside Send."""
    page.locator(".composer button[aria-label='More ways to send']").click()
    page.locator(".action-menu [role=menuitem]", has_text=item).first.click()


def answer(page, yes=True):
    """Answer the app's question (dialog.rs): its yes button, or Cancel.
    Returns what it asked."""
    dialog = page.locator(".modal.dialog")
    dialog.wait_for()
    asked = dialog.locator("p").inner_text()
    buttons = dialog.locator(".dialog-buttons button")
    (buttons.last if yes else buttons.first).click()
    dialog.wait_for(state="detached")
    return asked


def appears(locator, timeout=3000):
    """Whether `locator` shows up within `timeout` ms (what follows a click
    may take a moment)."""
    try:
        locator.first.wait_for(timeout=timeout)
        return True
    except Exception:
        return False


def wait_saved(page):
    """Wait for every open editor to have saved (autosave.rs)."""
    page.wait_for_timeout(100)  # the editor notices a change on the next tick
    page.wait_for_function(
        "[...document.querySelectorAll('.autosave-state')].every(e => e.innerText.trim() === 'Saved')", timeout=8000)


def go(page, path):
    """Move within the app (no reload), as a link click does."""
    page.evaluate("""path => {
        const a = Object.assign(document.createElement('a'), {href: path});
        document.body.append(a); a.click(); a.remove();
    }""", path)


def mock_last():
    with urllib.request.urlopen(f"http://127.0.0.1:{MOCK_PORT}/last") as r:
        return r.read().decode()


def mock_model_lists():
    """How many times the mock provider was asked for its models."""
    with urllib.request.urlopen(f"http://127.0.0.1:{MOCK_PORT}/model-lists") as r:
        return int(r.read())


def check_model_cache(s, ids):
    print(f"- {s.name} model lists are kept")
    page, f, w = s.page, s.failures, s.where("model cache")
    api = s.context.request
    conn = next(c for c in api.get("/api/connections").json() if c["name"] == "Mock")
    api.post(f"/api/connections/{conn['id']}/models")
    start = mock_model_lists()
    # In a chat: opening the model list again, and after picking, asks nobody.
    chat = api.post("/api/chats", data={"characters": [ids["aki"]]}).json()
    # The list is asked for as the chat opens, not when it's first opened.
    with page.expect_response(lambda r: r.url.endswith(f"/api/connections/{conn['id']}/models"), timeout=8000):
        s.goto(f"/chat/{chat['id']}")
    chip = page.locator(".reply-with button.choose-button[aria-label=Model]")
    current = chip.inner_text().strip()
    chip.click()
    pop = page.locator(".search-pop")
    f.check(w, "Loading" not in pop.inner_text() and pop.locator("li[role=option]").count() > 10,
            f"opened for the first time, the model list is already there ({pop.locator('li[role=option]').count()} models)")
    page.keyboard.press("Escape")
    for _ in range(2):
        chip.click()
        page.wait_for_selector(".search-pop li[role=option]", timeout=5000)
        page.keyboard.press("Escape")
    other = "mock-small" if "mock-small" not in current else "mock-large"
    chip.click()
    page.locator(".search-pop li[role=option]", has_text=other).click()
    page.wait_for_function(f"document.querySelector('.reply-with button[aria-label=Model]').innerText.includes('{other}')", timeout=5000)
    chip.click()
    page.wait_for_selector(".search-pop li[role=option]", timeout=5000)
    page.keyboard.press("Escape")
    f.check(w, mock_model_lists() == start, f"the chat's model list is fetched once and kept ({mock_model_lists() - start} more fetches)")
    # Editing the connection: the same list, until ↻ asks again.
    s.goto("/connections")
    page.locator("article.card", has_text="Mock").locator("a", has_text="Edit").click()
    page.locator(".combobox-toggle").click()
    page.wait_for_selector(".combobox-list li[role=option]", timeout=5000)
    page.keyboard.press("Escape")
    f.check(w, mock_model_lists() == start, "the connection editor uses the same list")
    page.locator("button[title='Fetch the model list again from the provider']").click()
    for _ in range(50):  # the fetch goes through the server
        if mock_model_lists() > start:
            break
        page.wait_for_timeout(100)
    f.check(w, mock_model_lists() == start + 1, f"↻ fetches it again ({mock_model_lists() - start})")
    api.put(f"/api/connections/{conn['id']}/model", data=json.dumps(current), headers={"content-type": "application/json"})
    api.delete(f"/api/chats/{chat['id']}")
    s.no_errors("model cache")


def picked_centred(page):
    """Whether the open picker's highlighted option is its ticked one, in
    the middle of the list (within a row)."""
    return page.evaluate("""() => {
        const ul = document.querySelector('.search-pop .combobox-list');
        const li = ul && ul.querySelector('li.highlight');
        if (!li || li.getAttribute('aria-selected') !== 'true') return false;
        const u = ul.getBoundingClientRect(), l = li.getBoundingClientRect();
        return ul.scrollTop > 0 && Math.abs((l.top + l.bottom) / 2 - (u.top + u.bottom) / 2) <= l.height;
    }""")


def check_reply_with(s, ids):
    print(f"- {s.name} switching connection, model and preset in a chat")
    page, f, w = s.page, s.failures, s.where("reply with")
    api = s.context.request
    chat = api.post("/api/chats", data={"characters": [ids["aki"]]}).json()
    s.goto(f"/chat/{chat['id']}")
    bar = page.locator(".reply-with")
    chip = lambda label: bar.locator(f"button.choose-button[aria-label={label}]")
    f.check(w, "Mock" in chip("Connection").inner_text() and "mock-large" in chip("Model").inner_text()
            and chip("Preset").inner_text().strip() != "", f"the next reply's connection, model and preset show ({bar.inner_text()!r})")
    s.shot("reply-with", whole=False)
    conn = next(c for c in api.get("/api/connections").json() if c["name"] == "Mock")

    # The model: picked from the provider's list, used by the next swipe.
    chip("Model").click()
    page.wait_for_selector(".search-pop li[aria-selected=true]", timeout=5000)
    page.wait_for_timeout(100)
    f.check(w, picked_centred(page), "the model list, once it arrives, shows the current model in the middle")
    page.locator(".search-pop li[role=option]", has_text="mock-small").click()
    page.wait_for_function("document.querySelector('.reply-with button[aria-label=Model]').innerText.includes('mock-small')", timeout=5000)
    f.check(w, next(c for c in api.get("/api/connections").json() if c["id"] == conn["id"])["model"] == "mock-small",
            "picking a model changes the connection's model")
    page.locator("article.msg").last.locator("button[title^='Generate a new swipe']").click()
    page.wait_for_selector(".composer button.danger", timeout=8000)
    page.wait_for_selector(".composer button[type=submit]", timeout=20000)
    f.check(w, '"mock-small"' in mock_last(), "the next swipe is written by it")
    page.wait_for_timeout(300)
    page.locator("article.msg").last.hover()
    page.locator("article.msg").last.locator("button[aria-haspopup=menu]").click()
    page.locator(".action-menu [role=menuitem]", has_text="Swipes").click()
    models = page.locator(".modal[aria-label=Swipes] .swipe-model").all_inner_texts()
    f.check(w, "mock-small" in models, f"the swipes list says which model wrote each ({models})")
    page.keyboard.press("Escape")
    api.put(f"/api/connections/{conn['id']}/model", data=json.dumps("mock-large"), headers={"content-type": "application/json"})

    # The connection: your setting.
    chip("Connection").click()
    page.locator(".search-pop li[role=option]", has_text="Claude").click()
    page.wait_for_function("document.querySelector('.reply-with button[aria-label=Connection]').innerText.includes('Claude')", timeout=5000)
    f.check(w, api.get("/api/settings").json()["connection_id"] != conn["id"], "picking a connection changes your setting")
    chip("Connection").click()
    page.locator(".search-pop li[role=option]", has_text="Mock").click()
    page.wait_for_function("document.querySelector('.reply-with button[aria-label=Connection]').innerText.includes('Mock')", timeout=5000)

    # The preset: Settings' one, or the character's own while it has one.
    other = api.post("/api/presets", data={"name": "Terse", "blocks": [], "id": "00000000-0000-0000-0000-000000000000"}).json()
    page.wait_for_timeout(300)
    chip("Preset").click()
    page.locator(".search-pop li[role=option]", has_text="Terse").click()
    page.wait_for_function("document.querySelector('.reply-with button[aria-label=Preset]').innerText.includes('Terse')", timeout=5000)
    f.check(w, api.get("/api/settings").json()["preset_id"] == other["id"], "picking a preset changes the one in Settings")
    chip("Preset").click()
    f.check(w, page.locator(".search-pop").count() == 1 and page.locator(".search-pop .search-note").count() == 0,
            "without an override, the picker is like any other")
    page.keyboard.press("Escape")
    api.put(f"/api/characters/{ids['aki']}/defaults", data={"preset_id": ids["preset"]})
    page.wait_for_function("!document.querySelector('.reply-with button[aria-label=Preset]').innerText.includes('Terse')", timeout=5000)
    f.check(w, "Terse" not in chip("Preset").inner_text(), "a character's own preset shows instead, as it's what's used")
    f.check(w, bar.locator(".info, button[title^='Stop using']").count() == 0, "with nothing beside it saying so")
    chip("Preset").click()
    note = page.locator(".search-pop .search-note")
    f.check(w, appears(note) and "changes that override and not the global preset" in note.inner_text(),
            "opened, the picker says the character has an override, and what picking does")
    s.shot("preset-override", whole=False)
    remove = note.locator("button", has_text="Remove preset override")
    remove.hover()
    f.check(w, remove.evaluate("b => getComputedStyle(b).backgroundColor") != page.locator(".search-pop").evaluate("p => getComputedStyle(p).backgroundColor"),
            "its button shows it's hovered")
    remove.click()
    f.check(w, appears(page.locator(".search-pop")) and page.wait_for_selector(".search-pop .search-note", state="detached", timeout=5000) is None,
            "removing the override takes the note away")
    page.wait_for_function("document.querySelector('.reply-with button[aria-label=Preset]').innerText.includes('Terse')", timeout=5000)
    f.check(w, api.get(f"/api/characters/{ids['aki']}").json().get("preset_id") is None,
            "and the override can be removed from there")
    api.put("/api/settings", data={**api.get("/api/settings").json(), "preset_id": ids["preset"]})
    s.goto("/")  # leave the chat before it goes
    api.delete(f"/api/presets/{other['id']}")
    api.delete(f"/api/chats/{chat['id']}")
    s.no_errors("reply with")


def check_autosave(s, ids):
    print(f"- {s.name} autosave")
    page, f, w = s.page, s.failures, s.where("autosave")
    api = s.context.request
    preset_url = f"/api/presets/{ids['preset']}"
    original = api.get(preset_url).json()
    # The server refuses a save edited from an old version, sending the current one.
    stale = api.put(preset_url, data={**original, "name": "Stale"}, headers={"if-match": '"0000000000000000"'})
    f.check(w, stale.status == 409 and stale.json()["name"] == original["name"] and stale.headers.get("etag"),
            f"a save of an old version is refused with the current one ({stale.status})")
    s.goto(f"/presets/{ids['preset']}")
    f.check(w, page.locator(".page-head button", has_text="Save").count() == 0, "editors have no Save button")
    revert = page.locator(".autosave button", has_text="Revert")
    f.check(w, revert.is_disabled() and revert.inner_text() == "Revert changes" and "when opened" in (revert.get_attribute("title") or ""),
            f"Revert starts disabled ({revert.inner_text()!r}, {revert.get_attribute('title')!r})")
    f.check(w, page.locator(".autosave > *").first.inner_text() == "Revert changes",
            "the saving status comes after the buttons")

    # Revert goes back to when the editor opened; Checkpoint moves that.
    name = page.locator("input[aria-label='Preset name']")
    name.fill("Renamed once")
    wait_saved(page)
    f.check(w, api.get(preset_url).json()["name"] == "Renamed once", "a change saves by itself")
    f.check(w, revert.is_enabled() and "name" in (revert.get_attribute("title") or ""),
            f"Revert says what it undoes ({revert.get_attribute('title')!r})")
    revert.click()
    wait_saved(page)
    f.check(w, api.get(preset_url).json()["name"] == original["name"] and name.input_value() == original["name"],
            "Revert goes back to when the editor opened")
    name.fill("Checkpointed")
    wait_saved(page)
    page.locator(".autosave button", has_text="Checkpoint").click()
    f.check(w, "checkpoint" in (revert.get_attribute("title") or "") and revert.is_disabled(),
            f"Checkpoint moves Revert's point ({revert.get_attribute('title')!r})")
    name.fill("After the checkpoint")
    wait_saved(page)
    revert.click()
    wait_saved(page)
    f.check(w, api.get(preset_url).json()["name"] == "Checkpointed", "Revert goes back to the checkpoint, not the opening")
    name.fill(original["name"])
    wait_saved(page)

    # A reply right after a change uses it: the reply waits for the save.
    mark = f"ZEBRA-{s.name}"
    block = page.locator("li[data-row='b:00000000-0000-0000-0000-0000000000a1']")  # "Style guide"
    block.locator(".block-name").click()
    area = block.locator("textarea").first
    area.fill(f"Write vividly. {mark}")
    go(page, f"/chat/{ids['chat']}")  # at once, before the save's wait is over
    page.wait_for_selector(".composer textarea")
    said = f"Hello from the {s.name} autosave check"
    page.locator(".composer textarea").fill(said)
    page.locator(".composer button[type=submit]").click()
    page.wait_for_selector(".composer button.danger", timeout=8000)
    # The reply shows as started before its request reaches the provider.
    deadline = time.time() + 8
    while said not in mock_last() and time.time() < deadline:
        time.sleep(0.1)
    sent = mock_last()
    f.check(w, said in sent and mark in sent, "a reply sent right after an edit is written from the edit")
    page.locator(".composer button.danger").click()
    page.wait_for_selector(".composer button[type=submit]", timeout=8000)

    # A change that can't be saved stops the reply, saying why.
    page.route("**/api/presets/*", lambda route: route.fulfill(status=500, body='{"error":"disk full"}')
               if route.request.method == "PUT" else route.continue_())
    go(page, f"/presets/{ids['preset']}")
    page.wait_for_selector("input[aria-label='Preset name']")
    page.locator("input[aria-label='Preset name']").fill("Won't save")
    page.wait_for_selector(".autosave .error", timeout=5000)
    f.check(w, "disk full" in page.locator(".autosave .error").inner_text() and
            page.locator(".autosave button", has_text="Retry").count() == 1, "a failed save says so, with Retry")
    go(page, f"/chat/{ids['chat']}")
    page.wait_for_selector(".composer textarea")
    count = page.locator("article.msg").count()
    page.locator(".composer textarea").fill("Again")
    page.locator(".composer button[type=submit]").click()
    page.wait_for_selector(".composer-wrap .error", timeout=8000)
    err = page.locator(".composer-wrap .error").inner_text()
    f.check(w, "Couldn't save the preset" in err and "wasn't started" in err, f"the reply isn't started ({err[:90]!r})")
    f.check(w, page.locator("article.msg").count() == count, "and nothing was added to the chat")
    page.unroute("**/api/presets/*")
    f.check(w, api.get(preset_url).json()["name"] == original["name"], "the failed change isn't on the server")

    # Two tabs editing different fields of one character: both are kept,
    # and each tab shows the other's change.
    other = s.context.new_page()
    s.goto(f"/characters/{ids['aki']}?tab=card")
    other.goto(f"/characters/{ids['aki']}?tab=card")
    other.wait_for_selector(".page-head")
    field = lambda pg, label: pg.locator("label", has=pg.locator(".field-label", has_text=label)).locator("textarea").first
    before = api.get(f"/api/characters/{ids['aki']}").json()["fields"]
    field(page, "Personality").fill("Tab one's personality.")
    field(other, "Scenario").fill("Tab two's scenario.")
    wait_saved(page)
    wait_saved(other)
    page.wait_for_timeout(800)
    now = api.get(f"/api/characters/{ids['aki']}").json()["fields"]
    f.check(w, now["personality"] == "Tab one's personality." and now["scenario"] == "Tab two's scenario.",
            f"edits of different fields in two tabs are both kept ({now['personality'][:20]!r}, {now['scenario'][:20]!r})")
    f.check(w, field(page, "Scenario").input_value() == "Tab two's scenario.", "a tab shows the other tab's change")
    other.close()
    api.put(f"/api/characters/{ids['aki']}", data=before)
    # Saved at once, one may be refused (409) and merged: as it should, but
    # the browser logs it.
    s.errors[:] = [e for e in s.errors if "status of 409" not in e]
    s.no_errors("autosave")


def avatar_shapes(page):
    """Each shown picture's width / height and corner radius."""
    return page.evaluate("""[...document.querySelectorAll('.avatar')].filter(a => a.offsetWidth > 0).map(a => {
        const r = a.getBoundingClientRect();
        return [r.width / r.height, parseFloat(getComputedStyle(a).borderTopLeftRadius)];
    })""")


def check_library(s, ids):
    print(f"- {s.name} characters and chats lists")
    page, f, w = s.page, s.failures, s.where("library")
    api = s.context.request
    brannoch = next(c["id"] for c in api.get("/api/characters").json() if c["name"].startswith("Brannoch"))
    names = lambda: [t.get_attribute("title") for t in page.locator(".grid .tile").all()]

    def shapes_ok(where):
        shapes = avatar_shapes(page)
        bad = [x for x in shapes if abs(x[0] - 2 / 3) > 0.02 or x[1] <= 0]
        f.check(w, shapes and not bad, f"pictures on {where} are 2:3 with rounded corners ({len(shapes)} shown, {bad[:3]})")

    # Characters: most recently active first, the picture and name only.
    # (Other checks chat at the same time, so which is first now isn't
    # known: a chat started here is.)
    s.goto("/characters")
    page.wait_for_selector(".grid .tile")
    f.check(w, page.locator(".tile .clamp3, .tile .muted").count() == 0 and page.get_by_text("Import Character Card").count() == 0,
            "tiles show no preview text, and there is no import blurb")
    shapes_ok("the characters page")
    chat = api.post("/api/chats", data={"characters": [brannoch]}).json()
    page.wait_for_function("document.querySelector('.grid .tile')?.title.startsWith('Brannoch')", timeout=5000)
    f.check(w, names()[0].startswith("Brannoch"), f"a new chat moves its character to the front ({names()[:2]})")
    s.shot("characters-by-activity", whole=False)

    # Chats: filtered by character, in the address.
    s.goto(f"/?character={ids['aki']}")
    page.wait_for_selector(".list-item")
    rows = page.locator("ul.list.card .list-item")
    # (Group chats made by other checks can have others too.)
    with_ = lambda id: [c for c in api.get("/api/chats").json() if id in [m["character_id"] for m in c["cast"]]]
    akis = with_(ids["aki"])
    f.check(w, rows.count() == len(akis) and all("Aki" in t for t in rows.all_inner_texts()),
            f"the filter shows only that character's chats ({rows.count()} of {len(akis)})")
    f.check(w, "Aki" in page.locator("button.choose-button[aria-label='Show chats with']").inner_text(), "the filter names the character")
    shapes_ok("the chats page")
    page.locator("button.choose-button[aria-label='Show chats with']").click()
    page.locator(".search-pop li[role=option]", has_text="All characters").click()
    page.wait_for_function("location.search === ''", timeout=5000)
    f.check(w, page.locator("ul.list.card .list-item", has_text="Brannoch").count() >= 1, "“All characters” shows every chat")
    page.locator("button.choose-button[aria-label='Show chats with']").click()
    page.locator(".search-pop li[role=option]", has_text="Brannoch").click()
    page.wait_for_function(f"location.search === '?character={brannoch}'", timeout=5000)
    rows_now = page.locator("ul.list.card .list-item")
    f.check(w, rows_now.count() == len(with_(brannoch)) and all("Brannoch" in t for t in rows_now.all_inner_texts()),
            "picking a character filters to it")
    # Leaving a chat comes back to the filtered list.
    page.locator("ul.list.card .list-item").first.click()
    page.wait_for_selector(".chat-head")
    shapes_ok("the chat page")
    phone = page.viewport_size["width"] <= ONE_COLUMN
    if not phone:
        f.check(w, appears(page.locator(".side-panel.open ul.list.card .list-item")) and
                page.locator(".side-panel.open ul.list.card .list-item").count() == 1,
                "the filtered chats list stays beside the chat opened from it")
    page.locator(".chat-head a.chat-close").click()
    if phone:
        page.wait_for_function("location.pathname === '/' && location.search === ''", timeout=5000)
    else:
        page.wait_for_function(f"location.pathname === '/' && location.search === '?character={brannoch}'", timeout=5000)
        page.wait_for_selector("ul.list.card .list-item")
        f.check(w, page.locator("ul.list.card .list-item").count() == 1, "closing the chat brings its panel back as the page")
    s.shot("chats-filtered", whole=False)
    api.delete(f"/api/chats/{chat['id']}")
    s.no_errors("library")


def check_character_page(s, ids):
    print(f"- {s.name} character page")
    s.goto(f"/characters/{ids['aki']}")
    page, f, w = s.page, s.failures, s.where("character page")
    # Linking a lorebook updates in place: the page isn't rebuilt.
    page.evaluate("document.querySelector('.page h1').dataset.mark = 'kept'")
    # The card's own lorebook, at the end of the card, as other lorebooks are listed.
    page.locator(".tabs .tab", has_text="Card").click()
    book = page.locator(".card-lorebook .list-item")
    f.check(w, book.count() == 1 and "Aki's card lorebook" in book.inner_text() and "1 entry" in book.inner_text(),
            f"the card's lorebook is listed by name ({book.inner_text() if book.count() else None!r})")
    f.check(w, book.locator("a[title=Export]").get_attribute("href") == f"/api/characters/{ids['aki']}/lorebook/export"
            and book.locator("button[title=Delete]").count() == 1, "with Export and Delete, as in Lorebooks")
    exported = s.context.request.get(f"/api/characters/{ids['aki']}/lorebook/export")
    f.check(w, exported.ok and "nine tails" in exported.text() and "Aki" in (exported.headers.get("content-disposition") or ""),
            "it exports as a lorebook file")
    # Export, delete, import: the same book.
    before = s.context.request.get(f"/api/characters/{ids['aki']}/lorebook").json()
    book.locator("button[title=Delete]").click()
    asked = answer(page)
    page.locator(".card-lorebook", has_text="no lorebook").wait_for()
    f.check(w, "can't be reverted" in asked, f"deleting it says it's for good ({asked!r})")
    page.locator(".card-lorebook label", has_text="Import").locator("input[type=file]").set_input_files(
        files=[{"name": "aki.lorebook.json", "mimeType": "application/json", "buffer": exported.body()}])
    book.wait_for()
    after = s.context.request.get(f"/api/characters/{ids['aki']}/lorebook").json()
    f.check(w, after == before, "imported back, it's the same lorebook")
    book.locator("a.grow").click()
    page.wait_for_selector(".lorebook-editor")
    f.check(w, page.locator(".lorebook-editor input.title-input").get_attribute("placeholder") == "Aki's card lorebook",
            "its editor calls it the same")
    page.locator(".lorebook-editor .page-head a[title=Back]").click()
    page.wait_for_selector(".character-hub .tabs")
    page.evaluate("document.querySelector('.page h1').dataset.mark = 'kept'")
    page.locator(".tabs .tab", has_text="Settings").click()
    # The card's own lorebook is listed with the others, marked, not removable.
    card_row = page.locator(".lore-pick", has_text="card lorebook")
    f.check(w, card_row.count() == 1 and "card" in card_row.locator(".tag").inner_text()
            and card_row.locator("button[title=Remove]").count() == 0, "the card's lorebook is listed, marked “card”, not removable")
    page.locator("button", has_text="Add lorebook").click()
    page.locator(".search-pop input").fill("magic")
    page.locator(".search-pop input").press("Enter")
    page.wait_for_selector(".lore-pick:has-text('Old magic')", timeout=5000)
    page.wait_for_timeout(500)
    f.check(w, page.evaluate("document.querySelector('.page h1')?.dataset.mark") == "kept", "linking a lorebook doesn't rebuild the page")
    page.locator(".lore-pick", has_text="Old magic").locator("button[title=Remove]").click()
    # Chats with the character can default to a persona and a preset.
    section = page.locator("section", has=page.locator("h2", has_text="Chats with this character"))
    section.locator("button.choose-button[aria-label='New chat persona']").click()
    page.locator(".search-pop li[role=option]", has_text="Sir Reginald").click()
    page.wait_for_timeout(400)
    detail = s.context.request.get(f"/api/characters/{ids['aki']}").json()
    f.check(w, detail.get("persona_id") == "00000000-0000-0000-0000-0000000000b2", "a persona can be set for the character")
    chat = s.context.request.post("/api/chats", data={"characters": [ids["aki"]]}).json()
    prompt = json.dumps(s.context.request.post(f"/api/chats/{chat['id']}/prompt", data={}).json())
    f.check(w, "A knight." in prompt, "new chats start as that persona")
    older = json.dumps(s.context.request.post(f"/api/chats/{ids['chat']}/prompt", data={}).json())
    f.check(w, "A knight." not in older, "chats already started keep theirs")
    s.context.request.delete(f"/api/chats/{chat['id']}")
    section.locator("button[title='Use the default persona']").click()
    page.wait_for_timeout(400)
    f.check(w, s.context.request.get(f"/api/characters/{ids['aki']}").json().get("persona_id") is None, "and it can be cleared")
    # The first message and the alternates are one list, in order.
    page.locator(".tabs .tab", has_text="Card").click()
    # Empty text boxes are one line tall until something is typed.
    example = page.locator("label", has=page.locator(".field-label", has_text="Example dialogue")).locator("textarea")
    empty_h = example.evaluate("e => e.offsetHeight")
    example.focus()
    f.check(w, example.evaluate("e => e.offsetHeight") == empty_h and empty_h <= 44, f"an empty text box is one line ({empty_h}px), even focused")
    example.type("x")
    typed_h = example.evaluate("e => e.offsetHeight")
    f.check(w, typed_h > empty_h * 2, f"and opens up once typed in ({empty_h} -> {typed_h}px)")
    example.fill("")
    f.check(w, page.get_by_text("New chats open with the first").count() == 0, "no greetings explanation")
    f.check(w, page.locator(".field-label", has_text="First message").count() == 0, "no separate first message field")
    # Saving status, Revert and Checkpoint: on the left.
    bar, card = page.locator(".autosave").bounding_box(), page.locator(".character-hub .card").first.bounding_box()
    first_button = page.locator(".autosave button").first.bounding_box()
    f.check(w, abs(bar["x"] - card["x"]) <= 2 and abs(first_button["x"] - bar["x"]) <= 2,
            f"the saving status is on the left ({first_button['x']:.0f}, card at {card['x']:.0f})")
    # The card exports from a menu, as other menus are.
    page.locator("button[aria-label=Export]").click()
    exports = page.locator(".action-menu [role=menuitem]")
    f.check(w, exports.all_inner_texts() == ["PNG card (V3 + V2)", "CHARX", "JSON (V3)", "JSON (V2)"],
            f"Export lists the formats ({exports.all_inner_texts()})")
    with page.expect_download() as download:
        exports.filter(has_text="JSON (V3)").click()
    f.check(w, download.value.suggested_filename.endswith(".json"), f"and downloads one ({download.value.suggested_filename})")

    # Greetings: one at a time, as swipes are.
    greetings = page.locator(".field.greetings")
    box, count = greetings.locator("textarea"), greetings.locator(".swipe-count")
    first = box.input_value()
    tokens = greetings.locator(".tag.tokens")
    tokens.wait_for()
    first_tokens = tokens.inner_text()
    f.check(w, count.inner_text() == "1/1" and first.startswith(GREETING[:20]),
            f"the card's greeting is the first ({count.inner_text()})")
    f.check(w, greetings.locator("button[title='Previous greeting']").is_disabled()
            and greetings.locator("button[title='Next greeting']").is_disabled(), "with one, no arrows to go by")
    greetings.locator("button[title='Add a greeting']").click()
    f.check(w, count.inner_text() == "2/2" and box.input_value() == "", f"adding one shows it, empty ({count.inner_text()})")
    box.fill("Second")
    greetings.locator("button[title='Previous greeting']").click()
    f.check(w, count.inner_text() == "1/2" and box.input_value() == first, "the arrows go between them")
    # The list: to reorder, and to pick one.
    count.click()
    items = page.locator(".modal .swipe-item")
    f.check(w, items.count() == 2 and items.nth(0).locator(".tag", has_text="editing").count() == 1,
            "the list has them all, the one edited marked")
    f.check(w, items.nth(0).locator("button[title='Move up']").is_disabled(), "the first greeting can't move up")
    items.nth(1).locator("button[title='Move up']").click()
    f.check(w, page.locator(".modal .swipe-title strong").all_inner_texts() == ["First greeting", "Greeting 2"]
            and "Second" in items.nth(0).inner_text() and items.nth(1).locator(".tag", has_text="editing").count() == 1,
            f"greetings move up, the one edited with them ({[t[:40] for t in items.all_inner_texts()]})")
    s.shot("character-greetings-list", whole=False)
    items.nth(0).locator("button[title='Edit this greeting']").click()
    f.check(w, page.locator(".modal").count() == 0 and count.inner_text() == "1/2" and box.input_value() == "Second",
            "picking one edits it")
    f.check(w, tokens.inner_text() != first_tokens, f"its tokens are its own, at once ({first_tokens} -> {tokens.inner_text()})")
    s.shot("character-greetings", whole=False)
    wait_saved(page)
    saved = s.context.request.get(f"/api/characters/{ids['aki']}").json()["fields"]
    f.check(w, saved["first_mes"] == "Second" and saved["alternate_greetings"] == [first],
            f"the first one saves as the first message ({saved['first_mes'][:12]!r}, {len(saved['alternate_greetings'])} others)")
    # A new chat is named for when it started.
    page.locator(".character-head button", has_text="New chat").click()
    page.wait_for_selector(".chat-title")
    title = page.locator(".chat-title").inner_text().strip()
    f.check(w, re.fullmatch(r"\d{4}/\d{2}/\d{2} \d{2}:\d{2}:\d{2}", title) is not None,
            f"a new chat is titled '<date time>' ({title!r})")
    s.no_errors("character page")


def check_character_editor(s, ids):
    print(f"- {s.name} character editor")
    s.goto(f"/characters/{ids['aki']}?tab=card")
    page, f, w = s.page, s.failures, s.where("character editor")
    # Token counts: every prompt field with text has one, and the totals.
    totals = page.locator(".token-totals")
    totals.wait_for()
    text = totals.inner_text()
    m = re.search(r"Total: ≈?([\d,]+) tokens? · Permanent: ≈?([\d,]+) tokens?", text)
    f.check(w, m is not None and int(m[1].replace(",", "")) >= int(m[2].replace(",", "")) > 0,
            f"the editor shows total and permanent tokens ({text!r})")
    field = lambda label: page.locator(".field", has=page.locator(".field-label", has_text=re.compile(f"^{label}")))
    f.check(w, field("Description").locator(".tag.tokens").count() == 1, "a field with text shows its tokens")
    f.check(w, field("System prompt").locator(".tag.tokens").count() == 0, "an empty one doesn't")
    system = field("System prompt").locator("textarea")
    system.fill("Write as {{char}}, waiting at the shrine for {{user}}.")
    field("System prompt").locator(".tag.tokens").wait_for(timeout=5000)
    page.wait_for_function(f"!document.querySelector('.token-totals').innerText.includes({json.dumps(text)})", timeout=5000)
    f.check(w, totals.inner_text() != text, f"the totals follow ({totals.inner_text()!r})")
    # Greetings: the one shown, with its tokens.
    f.check(w, page.locator(".field.greetings .field-head .tag.tokens").count() == 1, "the greeting shows its tokens")
    # Tags are chips.
    tags = field("Tags")
    tags.locator("input[aria-label='Add a tag']").fill("fox, shrine")
    tags.locator("input[aria-label='Add a tag']").press("Enter")
    s.shot("character-editor", whole=False)
    wait_saved(page)
    saved = s.context.request.get(f"/api/characters/{ids['aki']}").json()["fields"]
    f.check(w, {"fox", "shrine"} <= set(saved["tags"]), f"tags typed with commas save one by one ({saved['tags']})")
    tags.locator("button[aria-label='Remove tag shrine']").click()
    system.fill("")
    wait_saved(page)
    # Renaming goes through a popup that can rename the character in chats.
    name = field("Name").locator("input")
    f.check(w, name.get_attribute("readonly") is not None, "the name isn't typed over in place")
    field("Name").locator("button", has_text="Rename").click()
    dialog = page.locator("[role=dialog][aria-label='Rename character']")
    dialog.wait_for()
    box = dialog.locator("input[aria-label='New name']")
    f.check(w, box.input_value() == "Aki", "the popup starts with the name")
    check = dialog.locator("input[type=checkbox]")
    f.check(w, check.count() == 1 and check.is_checked() and "chat" in dialog.inner_text(),
            "it offers to rename the character in its chats, ticked")
    s.shot("character-rename", whole=False)
    box.fill("Akiko")
    dialog.locator("button[type=submit]").click()
    dialog.wait_for(state="detached")
    page.wait_for_function("document.querySelector('.page h1')?.innerText.includes('Akiko')", timeout=5000)
    f.check(w, name.input_value() == "Akiko", "the editor shows the new name")
    messages = s.context.request.post(f"/api/chats/{ids['chat']}/prompt", data={}).json()
    f.check(w, "Akiko" in json.dumps(messages), "the chat's prompt uses the new name")
    s.goto(f"/chat/{ids['chat']}")
    page.wait_for_selector(".msg")
    authors = page.locator(".msg .name").all_inner_texts()
    f.check(w, any("Akiko" in a for a in authors) and not any(a.strip() == "Aki" for a in authors),
            f"its messages in the chat show the new name ({sorted(set(authors))[:4]})")
    # And back, without the chats: they keep the name they had.
    s.goto(f"/characters/{ids['aki']}?tab=card")
    field("Name").locator("button", has_text="Rename").click()
    dialog.wait_for()
    dialog.locator("input[aria-label='New name']").fill("Aki")
    dialog.locator("input[type=checkbox]").uncheck()
    f.check(w, "keep the name" in dialog.inner_text(), "unticked, it says past messages keep their name")
    dialog.locator("button[type=submit]").click()
    dialog.wait_for(state="detached")
    page.wait_for_function("document.querySelector('.page h1')?.innerText.trim() === 'Aki'", timeout=5000)
    s.goto(f"/chat/{ids['chat']}")
    page.wait_for_selector(".msg")
    authors = page.locator(".msg .name").all_inner_texts()
    f.check(w, any("Akiko" in a for a in authors), "the chat's messages kept “Akiko”")
    # Put the chat back as it was for the checks after this one.
    s.context.request.post(f"/api/characters/{ids['aki']}/rename", data={"name": "Aki", "in_chats": True})
    s.no_errors("character editor")


def check_stop_sequences(s, ids):
    print(f"- {s.name} stop sequences")
    s.goto(f"/presets/{ids['preset']}")
    page, f, w = s.page, s.failures, s.where("stop sequences")
    group = page.locator(".field[role=group]", has=page.locator(".field-label", has_text="Stop sequences"))
    group.scroll_into_view_if_needed()
    add = group.locator("input[aria-label='Add a stop sequence']")
    add.fill("{{user}}:")
    add.press("Enter")
    add.fill("###, with a comma")
    add.press("Enter")
    chips = [c.inner_text().strip() for c in group.locator(".chip-text").all()]
    f.check(w, chips[-2:] == ["{{user}}:", "###, with a comma"], f"stop sequences are chips, commas and all ({chips})")
    wait_saved(page)
    stop = s.context.request.get(f"/api/presets/{ids['preset']}").json()["sampling"]["stop"]
    f.check(w, stop[-2:] == ["{{user}}:", "###, with a comma"], f"and save ({stop})")
    group.locator("button[aria-label='Remove stop sequence ###, with a comma']").click()
    group.locator("button[aria-label='Remove stop sequence {{user}}:']").click()
    wait_saved(page)
    s.no_errors("stop sequences")


# ---------------------------------------------------------------- main

@contextlib.contextmanager
def fresh_server(exe, log_path):
    data = Path(tempfile.mkdtemp(prefix="shima-browser-"))
    log = open(log_path, "w")
    server = subprocess.Popen([str(exe), "--data-dir", str(data), "--port", str(PORT)], cwd=ROOT, stdout=log, stderr=subprocess.STDOUT)
    try:
        wait_for_server(server)
        yield seed(Api())
    finally:
        server.terminate()
        server.wait()
        log.close()
        shutil.rmtree(data, ignore_errors=True)


# ---------------------------------------------------------------- runner
#
# The work is split into items (a page pass or a check, at one size) shared
# out between workers that run side by side. Each worker is this script run
# again with --worker: its own shima, data, mock provider and browser, so
# workers can't change each other's data. Within a worker items run one
# after another on one fresh set of data per size, as the whole suite once
# did; a check mustn't rely on another having run before it.

def pages(ids):
    """Every page, screenshotted and checked for layout: (label, path, prepare)."""
    return [
        ("chats", "/", None),
        ("chat", f"/chat/{ids['chat']}", None),
        ("characters", "/characters", None),
        ("character", f"/characters/{ids['aki']}", None),
        ("character-card", f"/characters/{ids['aki']}?tab=card", None),
        ("character-lore", f"/characters/{ids['aki']}?tab=lore", None),
        ("characters-open", f"/characters?c={ids['aki']}", None),
        ("character-new", "/characters/new", None),
        ("presets", "/presets", None),
        ("preset", f"/presets/{ids['preset']}", lambda pg: [b.click() for b in pg.locator("li.block .block-name").all()[:3]]),
        ("lorebooks", "/lorebooks", None),
        ("lorebook", f"/lorebooks/{ids['world']}", None),
        ("character-lorebook", f"/characters/{ids['aki']}/lorebook", None),
        ("settings", "/settings", None),
        ("connections", "/connections", None),
        ("connection-new", "/connections/new", None),
        ("keys", "/keys", None),
        ("personas", "/personas", None),
        ("chat-preset", f"/chat/{ids['chat']}/presets/{ids['preset']}", None),
        ("chat-character", f"/chat/{ids['chat']}/characters/{ids['aki']}", None),
        ("chat-settings", f"/chat/{ids['chat']}/settings", None),
        ("chat-prompt", f"/chat/{ids['chat']}/prompt", None),
        ("connection-edit", "/connections", lambda pg: (pg.locator("article.card", has_text="Mock").locator("a", has_text="Edit").click(),
                                                        pg.wait_for_url("**/connections/*", timeout=5000))),
    ]


def check_stop(s, ids):
    print(f"- {s.name} stopping a reply")
    page, f, w = s.page, s.failures, s.where("stop")
    chat = s.context.request.post("/api/chats", data={"characters": [ids["aki"]]}).json()["id"]
    s.goto(f"/chat/{chat}")
    page.wait_for_selector("article.msg")
    page.locator(".composer textarea").fill("Which road?")
    page.locator(".composer button[type=submit]").click()
    streaming = page.locator(".msg.streaming .text")
    streaming.wait_for(timeout=5000)
    page.wait_for_function("(document.querySelector('.msg.streaming .text')?.innerText || '').includes('mountain')", timeout=10000)
    shown = page.evaluate("""() => { document.querySelector('.composer button.danger').click();
        return document.querySelector('.msg.streaming .text').innerHTML; }""")
    page.wait_for_selector(".composer button[type=submit]", timeout=10000)
    page.wait_for_timeout(300)
    kept = page.locator("article.msg .text").last.inner_html().replace("<!---->", "")
    f.check(w, shown and kept == shown.replace("<!---->", ""), "a stopped reply stays as it was")
    f.check(w, page.locator("article.msg").last.locator(".reply-icon[title='Stopped before it finished']").count() == 1,
            "and says it was stopped")


def check_group_chat(s, ids):
    print(f"- {s.name} group chat")
    page, f, w = s.page, s.failures, s.where("group chat")
    api = s.context.request
    bran = next(c["id"] for c in api.get("/api/characters").json() if c["name"].startswith("Brannoch"))
    chat = api.post("/api/chats", data={"characters": [ids["aki"], bran]}).json()
    s.goto(f"/chat/{chat['id']}")
    page.wait_for_selector("article.msg")
    page.locator(".composer textarea").fill("Hello, both of you.")
    page.locator(".composer button[type=submit]").click()
    # Both reply, one after the other.
    page.wait_for_function("document.querySelectorAll('article.msg:not(.streaming)').length === 4", timeout=20000)
    page.wait_for_selector(".composer button[type=submit]", timeout=10000)
    replies = page.locator("article.msg.char")
    names = [replies.nth(i).locator(".name").inner_text() for i in range(replies.count())]
    f.check(w, len(names) == 3 and names[1] == "Aki" and names[2].startswith("Brannoch"),
            f"each character replies, in order ({names})")
    aki_pic = replies.nth(1).locator(".msg-side img.avatar")
    f.check(w, aki_pic.count() == 1 and ids["aki"] in (aki_pic.get_attribute("src") or ""),
            "a reply shows its own character's picture")
    f.check(w, replies.nth(2).locator(".msg-side .avatar.placeholder").count() == 1,
            "and one without a picture its initial")
    s.shot("group-chat", whole=False)
    f.check(w, page.locator(".chat-head .avatars .avatar").count() == 2, "the header shows both pictures")

    def settled(count):
        page.wait_for_function(f"document.querySelectorAll('article.msg:not(.streaming)').length === {count}", timeout=20000)
        page.wait_for_selector(".composer button[type=submit]", timeout=10000)

    def last_name():
        return page.locator("article.msg").last.locator(".name").inner_text()

    def cast_panel(open):
        # On a phone it covers the chat, closed with its own button.
        shown = page.locator(".side-panel.open .cast-editor").count() > 0
        if shown and not open:
            page.locator(".side-panel a.panel-close").click()
        elif open and not shown:
            page.locator(".chat-tools a", has_text="Cast").click()
        page.locator(".cast-editor").wait_for(state="visible" if open else "detached")

    # The cast, beside the chat: all muted, a message gets no reply.
    cast_panel(True)
    members = page.locator(".cast-member")
    members.first.wait_for()
    f.check(w, members.count() == 2 and members.first.locator(".tag", has_text="lead").count() == 1,
            "the cast lists both, the first leading")
    nxt = page.locator(".cast-next")
    f.check(w, nxt.inner_text().startswith("Your next message gets replies from Aki, then Brannoch"),
            f"it says who replies next ({nxt.inner_text()!r})")
    f.check(w, "?tab=" in (members.first.locator("a").first.get_attribute("href") or ""),
            "a name opens its character at the tab last open")
    slider = members.nth(1).locator("input[type=range]")
    slider.fill("50")
    # What it says comes from the chat as saved.
    page.wait_for_function("document.querySelector('.cast-next').textContent.includes('Wastes (50% chance)')", timeout=5000)
    f.check(w, members.nth(1).locator(".cast-percent").inner_text() == "50%", "the chance slider sets it")
    slider.fill("100")
    page.wait_for_function("!document.querySelector('.cast-next').textContent.includes('chance')", timeout=5000)
    page.locator(".cast-editor button", has_text="Mute all").click()
    page.wait_for_function("document.querySelectorAll('.cast-member.muted').length === 2", timeout=5000)
    f.check(w, nxt.inner_text().startswith("Everyone is muted"), f"muted, it says so ({nxt.inner_text()!r})")
    s.shot("group-cast", whole=False)
    cast_panel(False)
    page.locator(".composer textarea").fill("Quiet, please.")
    page.locator(".composer button[type=submit]").click()
    settled(5)
    page.wait_for_timeout(800)
    f.check(w, page.locator("article.msg").count() == 5 and page.locator(".msg.streaming").count() == 0,
            "muted, nobody replies")
    # One on demand, muted or not: from the cast, or from the Send menu.
    cast_panel(True)
    members.nth(1).locator("button", has_text="Reply now").click()
    if s.name == "phone":
        f.check(w, appears(page.locator(".side-panel:not(.open)")) or page.locator(".cast-editor").count() == 0,
                "on a phone, the panel closes to show the reply")
    settled(6)
    cast_panel(False)
    f.check(w, last_name().startswith("Brannoch"), f"Reply now: that one replies ({last_name()})")
    send_menu(page, "Only Aki replies")
    settled(7)
    f.check(w, last_name() == "Aki", f"Only Aki replies: Aki does ({last_name()})")
    cast_panel(True)
    page.locator(".cast-editor button", has_text="Unmute all").click()
    page.wait_for_function("document.querySelectorAll('.cast-member.muted').length === 0", timeout=5000)
    # All in one: one reply, by both.
    page.locator(".cast-replies button", has_text="All in one").click()
    page.locator(".cast-replies button[aria-pressed=true]", has_text="All in one").wait_for(timeout=5000)
    cast_panel(False)
    page.locator(".composer textarea").fill("Together now.")
    page.locator(".composer button[type=submit]").click()
    settled(9)
    page.wait_for_timeout(500)
    last = page.locator("article.msg").last
    f.check(w, page.locator("article.msg").count() == 9 and last_name().startswith("Aki and Brannoch"),
            f"all in one: one reply, by both ({last_name()})")
    f.check(w, last.locator(".msg-side .avatars .avatar").count() == 2, "with both pictures")
    s.shot("group-together", whole=False)
    last.locator(".msg-side .avatar-button").click()
    f.check(w, appears(page.locator(".picture-viewer")), "clicking their avatars shows them bigger")
    page.keyboard.press("Escape")

    # A message made theirs together, in its editor: on Save.
    one = page.locator("article.msg.char").nth(1)
    one.hover()
    one.locator("button[title=Edit]").click()
    editing = page.locator("article.msg.editing")
    editing.locator("button[aria-label=Author]").click()
    several = page.locator(".search-pop .author-several input[type=checkbox]")
    f.check(w, appears(several), "the author list has Multiple characters")
    label = page.locator(".search-pop .author-several")
    box = several.bounding_box()
    words = label.evaluate("""e => { const r = document.createRange(); r.selectNodeContents(e);
        const rects = [...r.getClientRects()].filter(x => x.width > 0 && x.left > e.querySelector('input').getBoundingClientRect().right);
        return rects.map(x => [x.left, x.top + x.height / 2]); }""")
    middle = box["y"] + box["height"] / 2
    f.check(w, "Multiple characters" in label.inner_text() and words and all(abs(y - middle) <= 4 for _, y in words),
            f"the checkbox and its words are on one line ({box}, {words})")
    s.shot("author-multiple", whole=False)
    several.check()
    options = page.locator(".search-pop li[role=option]")
    f.check(w, options.count() == 2, f"which lists only the characters ({options.all_inner_texts()})")
    options.filter(has_text="Brannoch").click()
    f.check(w, page.locator(".search-pop").count() == 1 and page.locator(".search-pop li[aria-selected=true]").count() == 2,
            "ticking one keeps the list open, both ticked")
    # (On a phone its search box isn't focused, not to bring up the keyboard.)
    page.locator(".search-pop input[type=search]").press("Escape")
    f.check(w, page.locator(".search-pop").count() == 0, "Escape closes the list")
    f.check(w, editing.locator("button[aria-label=Author]").inner_text().startswith("Aki and Brannoch"), "the picker names both")
    f.check(w, editing.locator(".msg-side .avatars .avatar").count() == 2, "and its avatars show both before Save")
    one_id = editing.get_attribute("data-msg")
    # In view first: the click mustn't be what scrolls.
    editing.locator("button", has_text="Save").scroll_into_view_if_needed()
    page.wait_for_timeout(200)
    watch_top(page, f"article.msg[data-msg='{one_id}']")
    editing.locator("button", has_text="Save").click()
    page.wait_for_selector("article.msg.editing", state="detached", timeout=5000)
    page.wait_for_timeout(300)
    stray, start, seen = moved_by(page)
    f.check(w, stray <= 2, f"saving it doesn't jump the chat ({stray}px: {start} {seen})")
    saved = page.locator("article.msg.char").nth(1)
    f.check(w, saved.locator(".name").inner_text().startswith("Aki and Brannoch")
            and saved.locator(".msg-side .avatars .avatar").count() == 2, "saved, it's by both")

    # A character from the cast and back, twice: the second time its link is
    # the address its tab was changed to, and Back still comes to the cast.
    for step in range(2):
        cast_panel(True)
        members.first.locator("a").first.click()
        tabs = page.locator(".side-panel .tab")
        tabs.first.wait_for(timeout=5000)
        f.check(w, "/characters/" in page.evaluate("location.pathname"), f"a name opens its character (try {step + 1})")
        tabs.nth(2 - step).click()
        page.wait_for_function("location.search.includes('tab=')", timeout=5000)
        page.locator(".side-panel .page-head a[title=Back]").first.click()
        page.wait_for_function("location.pathname.endsWith('/cast')", timeout=5000)
        f.check(w, page.locator(".side-panel.open .cast-editor").count() == 1, f"and Back comes to the cast (try {step + 1})")
    # Reordering the cast leaves the chat where it is, though what's above
    # it changes (the lead's notes).
    cast_panel(True)
    page.evaluate("""() => {
        const m = document.querySelector('.messages');
        m.scrollTop = m.scrollHeight / 3;
    }""")
    page.wait_for_timeout(100)
    where = """() => {
        const m = document.querySelector('.messages');
        const top = m.getBoundingClientRect().top;
        const first = [...m.querySelectorAll('article.msg')].find(a => a.getBoundingClientRect().bottom > top + 50);
        return [first.dataset.msg, Math.round(first.getBoundingClientRect().top), document.querySelectorAll('.creator-notes').length];
    }"""
    before = page.evaluate(where)
    first = members.first.bounding_box()
    drag(page, members.nth(1).locator(".handle"), first["y"] + 4)
    page.mouse.up()
    page.wait_for_function("document.querySelector('.cast-member .clamp').textContent.startsWith('Brannoch')", timeout=5000)
    page.wait_for_timeout(500)
    after = page.evaluate(where)
    f.check(w, before[2] == 1 and after[2] == 0 and before[:2] == after[:2],
            f"reordering the cast doesn't move the chat ({before} → {after})")
    first = members.first.bounding_box()
    drag(page, members.nth(1).locator(".handle"), first["y"] + 4)
    page.mouse.up()
    page.wait_for_function("document.querySelector('.cast-member .clamp').textContent.startsWith('Aki')", timeout=5000)
    cast_panel(False)

    # The chats list shows both, and either character's filter finds it.
    for who in (ids["aki"], bran):
        go(page, f"/?character={who}")
        row = page.locator(".list-item", has_text=chat["title"])
        f.check(w, appears(row), f"the chat is listed with each of its characters ({who})")
    f.check(w, row.locator(".avatars .avatar").count() == 2, "with both pictures")
    go(page, f"/characters/{bran}")
    row = page.locator(".list-item", has_text=chat["title"])
    f.check(w, appears(row.locator(".avatars .avatar")), "a character's chats show their pictures")

    # A new chat with the same cast, from its panel, named for when.
    go(page, f"/chat/{chat['id']}")
    cast_panel(True)
    page.locator(".cast-editor button", has_text="New chat with this cast").click()
    page.wait_for_function("id => location.pathname.startsWith('/chat/') && !location.pathname.includes(id)", arg=chat["id"], timeout=5000)
    head = page.locator(".chat-head")
    f.check(w, appears(head.locator(".avatars")), "the new chat has the cast")
    f.check(w, re.search(r"\d{4}/\d{2}/\d{2} \d{2}:\d{2}:\d{2}", head.inner_text()) is not None,
            f"named for when it started ({head.inner_text()!r})")
    s.no_errors("group chat")


def check_chat_info(s, ids):
    print(f"- {s.name} chat info")
    page, f, w = s.page, s.failures, s.where("chat info")
    chat = s.context.request.post("/api/chats", data={"characters": [ids["aki"]]}).json()["id"]
    s.goto(f"/chat/{chat}")
    first = page.locator("article.msg").first
    f.check(w, appears(first.locator(".msg-stats span", has_text="#0")), "messages are numbered from 0")
    f.check(w, appears(first.locator(".msg-stats span[title$=tokens]")), "and show their size")
    f.check(w, first.locator(".reply-icon").count() == 0, "a greeting wasn't written by a model: no reply icons")
    ring = page.locator(".composer-wrap .context-ring")
    ring_says = lambda text: page.wait_for_function(
        "t => document.querySelector('.composer-wrap .context-ring')?.getAttribute('title')?.includes(t)", arg=text, timeout=5000)
    ring_says("1 out of 1 messages will be sent")
    f.check(w, re.match(r"^≈?[\d,]+ out of [\d,]+ tokens used\n", ring.get_attribute("title") or ""),
            f"the ring says how full the prompt is ({ring.get_attribute('title')!r})")
    page.locator(".composer textarea").fill("Which road?")
    page.locator(".composer button[type=submit]").click()
    live = page.locator(".msg.streaming .msg-stats")
    f.check(w, appears(live.locator("span", has_text="#2")), "the reply being written has its number")
    timer = live.locator("span[title='How long it took to write']")
    f.check(w, appears(timer), "and a timer")
    before = timer.inner_text() if timer.count() else ""
    page.wait_for_timeout(400)
    after = timer.inner_text() if timer.count() else ""
    f.check(w, before != after or page.locator(".msg.streaming").count() == 0, f"that counts up ({before} → {after})")
    size = live.locator("span[title$=tokens]")
    f.check(w, appears(size), "and its size so far")
    first_size = size.inner_text() if size.count() else ""
    page.wait_for_timeout(1200)
    later_size = size.inner_text() if size.count() else ""
    f.check(w, first_size != later_size or page.locator(".msg.streaming").count() == 0, f"which grows as it's written ({first_size} → {later_size})")
    page.wait_for_selector(".composer button[type=submit]", timeout=20_000)
    reply = page.locator("article.msg").last
    f.check(w, appears(reply.locator(".reply-icon[title='Mock · mock-large']")), "a reply shows what wrote it")
    f.check(w, reply.locator(".reply-icon[title='Finished (stop)']").count() == 1, "and why it ended")
    f.check(w, appears(reply.locator(".msg-stats span[title='How long it took to write']", has_text="s")), "and how long it took")
    f.check(w, appears(reply.locator(".msg-stats span[title$=tokens]")), "and its size")
    ring_says("3 out of 3 messages will be sent")
    f.check(w, True, "the ring follows the chat")
    s.shot("chat-info", whole=False)
    s.no_errors("chat info")


def root_var(page, name):
    return page.evaluate("n => getComputedStyle(document.documentElement).getPropertyValue(n).trim()", name)


def wait_var(page, name, value, timeout=5000):
    page.wait_for_function("([n, v]) => getComputedStyle(document.documentElement).getPropertyValue(n).trim() === v",
                           arg=[name, value], timeout=timeout)
    return True


def check_themes(s, ids):
    print(f"- {s.name} themes")
    page, f, w = s.page, s.failures, s.where("themes")
    api = s.context.request
    built_in = {"Dark": "00000000-0000-0000-0000-000000000000", "Light": "00000000-0000-0000-0000-000000000001"}
    try:
        s.goto("/themes")
        row = lambda name: page.locator(f".looks .list-item[data-look='{name}']")
        f.check(w, row("Dark").count() == 1 and row("Light").count() == 1, "Dark and Light come with shima")
        f.check(w, row("Dark").locator(".look-text", has_text="Built in").count() == 1, "and say they're built in")
        f.check(w, row("Dark").locator(".tag", has_text="in use").count() == 1, "Dark is in use to begin with")
        row("Light").locator("button", has_text="Use").click()
        f.check(w, wait_var(page, "--bg", "#f4f4f6"), "Use applies a theme")
        f.check(w, page.wait_for_function(
            "getComputedStyle(document.documentElement).backgroundColor === 'rgb(244, 244, 246)'", timeout=3000) is not None,
            "to the whole page")  # the colors change over a moment
        f.check(w, "#f4f4f6" in (page.evaluate("localStorage.getItem('shima.theme')") or ""), "and keeps it for the next load")
        f.check(w, api.get("/api/settings").json().get("theme_id") == built_in["Light"], "it's saved in the settings")
        s.goto("/themes")
        f.check(w, root_var(page, "--bg") == "#f4f4f6" and row("Light").locator(".tag", has_text="in use").count() == 1,
                "after a reload it's still in use")
        s.shot("themes-light")
        s.goto(f"/chat/{ids['chat']}")
        s.shot("chat-light", whole=False)

        # Built-in ones can be changed or deleted, and imported again.
        s.goto("/themes")
        menu = lambda: page.locator(".page-head button[aria-haspopup=menu]").click()
        item = lambda name: page.locator(".action-menu [role=menuitem]", has_text=f"Import {name}")
        menu()
        f.check(w, item("Light").is_disabled() and "already here" in item("Light").inner_text(),
                "a built-in theme that's here as it came can't be imported again")
        page.keyboard.press("Escape")
        row("Light").locator("a.look-name").click()
        page.wait_for_url(f"**/themes/{built_in['Light']}", timeout=5000)
        hex_of = lambda label: page.locator(f".theme-hex[aria-label='{label} as hex']")
        hex_of("Accent").fill("#00aa00")
        hex_of("Accent").press("Enter")
        f.check(w, wait_var(page, "--accent", "#00aa00"), "a built-in theme can be changed")
        wait_saved(page)
        page.locator(".page-head a[title=Back]").click()
        menu()
        f.check(w, item("Light").is_enabled(), "changed, it can be imported again")
        item("Light").click()
        f.check(w, appears(page.locator(".looks .list-item[data-look='Light']").nth(1)), "as a new theme beside it")
        f.check(w, root_var(page, "--accent") == "#00aa00", "the changed one stays in use")
        row("Dark").locator("button[title=Delete]").click()
        answer(page)
        page.wait_for_selector(".looks .list-item[data-look='Dark']", state="detached", timeout=5000)
        menu()
        item("Dark").click()
        f.check(w, appears(row("Dark")), "a deleted one can be imported again")
        dark = [t for t in api.get("/api/themes").json() if t["name"] == "Dark"]
        f.check(w, len(dark) == 1 and dark[0]["id"] == built_in["Dark"] and dark[0].get("built_in") == built_in["Dark"],
                f"as it came, with its id, linked: later versions of shima update it ({dark})")
        light = [t for t in api.get("/api/themes").json() if t["name"] == "Light"]
        f.check(w, len(light) == 2 and sum(t["id"] == built_in["Light"] for t in light) == 1
                and sorted(str(t.get("built_in")) for t in light) == sorted([built_in["Light"], "None"]),
                f"a changed one, not linked; beside it, a copy that is ({light})")
        for t in api.get("/api/themes").json():
            if t["name"] == "Light" and t["id"] != built_in["Light"]:
                api.delete(f"/api/themes/{t['id']}")
        api.put(f"/api/themes/{built_in['Light']}", data={**api.get(f"/api/themes/{built_in['Light']}").json(), "colors": {**api.get(f"/api/themes/{built_in['Light']}").json()["colors"], "accent": "#3d5bd1"}})
        s.goto("/themes")

        # A new theme starts from the colors in use, and is shown while it's edited.
        page.locator(".page-head button", has_text="New theme").click()
        page.wait_for_url("**/themes/*", timeout=5000)
        page.locator(".theme-color").first.wait_for()
        f.check(w, page.locator("h2", has_text="Colors").count() == 1, "it says Colors")
        f.check(w, hex_of("Accent").input_value() == "#3d5bd1", f"a new theme starts from the one in use ({hex_of('Accent').input_value()})")
        f.check(w, page.locator(".theme-color").count() == 20, "every color can be changed")
        lefts = page.evaluate("[...document.querySelectorAll('.theme-hex')].map(e => Math.round(e.getBoundingClientRect().left))")
        f.check(w, len(set(lefts)) == 1, f"the hex boxes line up ({sorted(set(lefts))})")
        f.check(w, page.get_by_text("Behind everything").count() == 0 and page.get_by_text("Lines around and between elements").count() == 1,
                "colors are explained only where they need it")
        hex_of("Accent").fill("#F00")
        hex_of("Accent").press("Enter")
        f.check(w, wait_var(page, "--accent", "#ff0000"), "a typed color is shown at once, everywhere")
        hex_of("Accent").fill("nope")
        hex_of("Accent").press("Enter")
        page.wait_for_timeout(200)
        f.check(w, hex_of("Accent").input_value() == "#ff0000", "a color that isn't one is put back")

        # The picker: a square, a hue bar, channels, hex and the theme's other colors.
        page.evaluate("localStorage.removeItem('shima.color-picker')")
        swatch = page.locator(".color-swatch[aria-label='Accent']")
        swatch.click()
        pop = page.locator(".color-pop")
        f.check(w, appears(pop), "the swatch opens a picker")
        page.wait_for_timeout(300)  # brought into sight
        f.check(w, pop.bounding_box()["y"] + pop.bounding_box()["height"] <= page.viewport_size["height"] + 1,
                "all of it in sight")
        square = pop.locator(".color-square").bounding_box()
        page.mouse.click(square["x"] + square["width"] * 0.5, square["y"] + square["height"] * 0.25)
        page.wait_for_timeout(200)
        r, g, b = rgb(hex_of("Accent").input_value())
        f.check(w, abs(r - 191) <= 3 and abs(g - 96) <= 3 and abs(b - 96) <= 3,
                f"the square sets saturation and brightness ({hex_of('Accent').input_value()})")
        hue = pop.locator(".color-hue")
        box = hue.bounding_box()
        page.mouse.move(box["x"] + 2, box["y"] + box["height"] / 2)
        page.mouse.down()
        page.mouse.move(box["x"] + box["width"] / 3, box["y"] + box["height"] / 2, steps=5)
        page.mouse.up()
        r, g, b = rgb(hex_of("Accent").input_value())
        f.check(w, g > max(r, b) + 60, f"dragging the hue bar changes the hue, keeping the rest ({hex_of('Accent').input_value()})")
        before = hex_of("Accent").input_value()
        hue.focus()
        page.keyboard.press("Shift+ArrowRight")
        f.check(w, hex_of("Accent").input_value() != before, "and so do the arrow keys")
        num = lambda name: pop.locator(f".color-num[aria-label='{name} as a number']")
        f.check(w, num("Hue").count() == 1 and pop.locator("input[type=range][aria-label=Saturation]").count() == 1,
                "it starts with HSV sliders")
        num("Saturation").fill("0")
        num("Saturation").press("Enter")
        page.wait_for_timeout(100)
        r, g, b = rgb(hex_of("Accent").input_value())
        f.check(w, r == g == b, f"a typed channel sets it ({hex_of('Accent').input_value()})")
        pop.locator(".segmented button", has_text="RGB").click()
        f.check(w, num("Red").count() == 1 and num("Hue").count() == 0, "it switches to RGB")
        num("Red").fill("255")
        num("Red").press("Enter")
        f.check(w, wait_var(page, "--accent", "#ff" + hex_of("Accent").input_value()[3:]), "red can be set out of 255")
        pop.locator("input[type=range][aria-label=Blue]").fill("0")
        page.wait_for_timeout(100)
        f.check(w, hex_of("Accent").input_value().endswith("00"), f"the sliders set it ({hex_of('Accent').input_value()})")
        pop.locator(".segmented button", has_text="0–1").click()
        f.check(w, num("Red").input_value() == "1", f"out of 1, full red is 1 ({num('Red').input_value()})")
        pop.locator("input[aria-label=Hex]").fill("0f0")
        pop.locator("input[aria-label=Hex]").press("Enter")
        f.check(w, wait_var(page, "--accent", "#00ff00") and num("Green").input_value() == "1", "a hex color can be typed")
        num("Alpha").fill("0.5")
        num("Alpha").press("Enter")
        f.check(w, wait_var(page, "--accent", "#00ff0080") and hex_of("Accent").input_value() == "#00ff0080",
                "it has alpha, kept as #rrggbbaa")
        pop.locator("input[aria-label=Hex]").fill("00ff00ff")
        pop.locator("input[aria-label=Hex]").press("Enter")
        f.check(w, wait_var(page, "--accent", "#00ff00"), "opaque, it's #rrggbb again")
        s.shot("color-picker", whole=False)
        pop.locator(".color-chip[title='#1c1d22']").click()
        f.check(w, wait_var(page, "--accent", "#1c1d22"), "another of the theme's colors can be picked")
        page.keyboard.press("Escape")
        f.check(w, pop.count() == 0, "Esc closes it")
        swatch.click()
        f.check(w, num("Red").count() == 1 and num("Red").input_value() == "0.11", "it opens as it was left: RGB, out of 1")
        page.mouse.click(5, 5)
        f.check(w, pop.count() == 0, "and so does a click elsewhere")

        # Optional colors: unset, they follow another.
        muted = page.locator(".theme-color", has=page.locator(".theme-hex[aria-label='Muted text as hex']"))
        height = muted.bounding_box()["height"]
        hex_of("Muted text").fill("")
        hex_of("Muted text").press("Enter")
        f.check(w, wait_var(page, "--muted", root_var(page, "--text")), "an optional color left empty follows another")
        f.check(w, hex_of("Muted text").get_attribute("placeholder") == "Same as text" and muted.evaluate("e => e.classList.contains('unset')"),
                "and its box says which")
        f.check(w, muted.locator(".color-swatch.follows .color-dot").count() == 1, "its swatch shows a dot of what it follows")
        bold_swatch = page.locator(".color-swatch[aria-label=Bold]")
        f.check(w, bold_swatch.evaluate("e => e.classList.contains('unset')"), "one that's no color is struck out")
        f.check(w, muted.bounding_box()["height"] == height, "its row stays the same height")
        f.check(w, hex_of("Behind your messages").get_attribute("placeholder") == "None"
                and hex_of("Chat background").get_attribute("placeholder") == "None", "message and chat backgrounds are none unset")
        hex_of("Chat background").fill("#102030")
        hex_of("Chat background").press("Enter")
        f.check(w, wait_var(page, "--chat-bg", "#102030"), "the chat has a background color of its own")
        hex_of("Bold").fill("#c00")
        hex_of("Bold").press("Enter")
        f.check(w, wait_var(page, "--bold", "#cc0000"), "bold text can have a color of its own")
        page.locator("button[aria-label='Unset Bold']").click()
        f.check(w, wait_var(page, "--bold", ""), "and lose it again")

        # The rest of the look: fonts and sizes, and the background.
        f.check(w, page.locator("select[aria-label='Main font'] option").first.inner_text() == "System font", "the system's font is called that")
        page.locator("select[aria-label='Main font']").select_option(label="Serif")
        f.check(w, page.wait_for_function("getComputedStyle(document.body).fontFamily.startsWith('Georgia')", timeout=3000) is not None,
                "a font can be picked")
        page.locator("select[aria-label='Message font']").select_option(label="Other…")
        page.locator("input[aria-label='Message font: its name']").fill("Courier New")
        page.locator("input[aria-label='Message font: its name']").press("Enter")
        f.check(w, page.wait_for_function(
            "getComputedStyle(document.querySelector('.theme-color')).getPropertyValue('--chat-font').trim().startsWith('Courier New')",
            timeout=3000) is not None, "or named")
        num_of = lambda label: page.locator(f'.look-number input[aria-label="{label} as a number"]')
        num_of("Message text size").fill("20")
        num_of("Message text size").press("Enter")
        f.check(w, wait_var(page, "--chat-size", "20px"), "the message text size can be set")
        num_of("Blur strength").fill("12")
        num_of("Blur strength").press("Enter")
        page.locator("input[aria-label='Blur behind Panels']").check()
        xs = page.locator(".blur-toggle").evaluate_all("es => es.map(e => Math.round(e.getBoundingClientRect().left))")
        f.check(w, len(xs) == 6 and len(set(xs)) == 1, f"the fills can blur, their toggles in line ({xs})")
        page.locator("label.look-setting", has_text="Round corners").locator("input[type=checkbox]").uncheck()
        f.check(w, wait_var(page, "--radius", "0px"), "corners can be square")
        page.locator("label.look-setting", has_text="Round corners").locator("input[type=checkbox]").check()
        f.check(w, wait_var(page, "--radius", "8px"), "or round")
        f.check(w, page.wait_for_function("document.documentElement.classList.contains('blurred')", timeout=3000) is not None
                and page.locator(".card").first.evaluate("e => getComputedStyle(e, '::before').backdropFilter") == "blur(12px)",
                "panels set to blur blur what's behind them")
        num_of("Character avatar chat background").fill("40")
        num_of("Character avatar chat background").press("Enter")
        f.check(w, wait_var(page, "--character-picture", "0.4"), "the character's picture can be shown behind the chat")

        page.locator(".title-input").fill("Mine")
        wait_saved(page)
        mine = page.url.rsplit("/", 1)[1]
        saved = api.get(f"/api/themes/{mine}").json()
        f.check(w, saved["name"] == "Mine" and saved["colors"]["accent"] == "#1c1d22", "the theme is saved as it's edited")
        f.check(w, saved["colors"]["blurred"] == ["--panel"] and saved["style"]["blur_strength"] == 12, f"and which blur ({saved['colors']['blurred']})")
        f.check(w, saved["colors"]["muted"] is None and saved["style"]["text_size"] == 20 and saved["colors"]["chat_background"] == "#102030",
                f"unset colors and the style too ({saved['colors']['muted']}, {saved['style']})")
        f.check(w, page.locator(".look-use").count() == 1, "it says it's only shown while edited")
        s.shot("theme-editor")
        page.locator(".look-use button", has_text="Use this theme").click()
        page.wait_for_selector(".look-use", state="detached", timeout=5000)
        f.check(w, True, "it can be used from its page")
        s.goto(f"/chat/{ids['chat']}")
        backdrop = page.locator(".chat-backdrop")
        f.check(w, appears(backdrop) and backdrop.evaluate("e => getComputedStyle(e).opacity") == "0.4",
                "the chat has the character's picture behind it")
        page.locator(".chat-tools", has_text="Details").get_by_text("Details").first.click()
        page.locator(".side-panel.open").wait_for(timeout=5000)
        page.wait_for_timeout(300)
        centers = page.evaluate("""() => [document.querySelector('.chat-backdrop'), document.querySelector('.chat')]
            .map(e => { const r = e.getBoundingClientRect(); return Math.round(r.left + r.width / 2); })""")
        f.check(w, abs(centers[0] - centers[1]) <= 1, f"centered on the chat, with the side panel open too ({centers})")
        f.check(w, page.locator(".chat").evaluate("e => getComputedStyle(e).backgroundColor") == "rgb(16, 32, 48)"
                and page.locator(".chat-split").evaluate("e => getComputedStyle(e).backgroundColor") == "rgba(0, 0, 0, 0)",
                "the chat's column has its background, over the picture")
        s.shot("chat-backdrop", whole=False)
        s.goto("/themes")
        row("Mine").locator("button[title=Copy]").click()
        page.wait_for_url("**/themes/*", timeout=5000)
        f.check(w, page.locator(".title-input").input_value() == "Mine (copy)", "a theme can be copied")

        # Editing another shows it only while it's open.
        s.goto("/themes")
        f.check(w, row("Mine").locator(".tag", has_text="in use").count() == 1, "it's in use")
        row("Dark").locator("button[title=Copy]").click()
        page.wait_for_url("**/themes/*", timeout=5000)
        f.check(w, wait_var(page, "--bg", "#15161a") and page.locator(".title-input").input_value() == "Dark (copy)",
                "a copy opens to be edited, shown while it is")
        page.locator(".page-head a[title=Back]").click()
        f.check(w, wait_var(page, "--accent", "#1c1d22"), "leaving it goes back to the theme in use")
        for copy in ("Dark (copy)", "Mine (copy)"):
            row(copy).locator("button[title=Delete]").click()
            answer(page)
            page.wait_for_selector(f".looks .list-item[data-look='{copy}']", state="detached", timeout=5000)
        row("Mine").locator("button[title=Delete]").click()
        answer(page)
        f.check(w, wait_var(page, "--bg", "#15161a"), "deleting the theme in use goes back to Dark")
        s.no_errors("themes")
    finally:
        settings = api.get("/api/settings").json()
        api.put("/api/settings", data={**settings, "theme_id": None})
        kept = set()
        for t in api.get("/api/themes").json():
            if t["name"] in ("Dark", "Light") and t["name"] not in kept:
                kept.add(t["name"])
            else:
                api.delete(f"/api/themes/{t['id']}")


def check_layouts(s, ids):
    print(f"- {s.name} layouts")
    page, f, w = s.page, s.failures, s.where("layouts")
    api = s.context.request
    try:
        s.goto("/layouts")
        row = lambda name: page.locator(f".looks .list-item[data-look='{name}']")
        f.check(w, row("Rows").locator(".look-text", has_text="Built in").count() == 1, "built-in ones say so")
        f.check(w, row("Rows").locator(".tag", has_text="in use").count() == 1 and row("Bubbles").count() == 1,
                "Rows and Bubbles come with shima, Rows in use")
        row("Bubbles").locator("button", has_text="Use").click()
        f.check(w, page.wait_for_function(
            "['bubbles', 'user-right'].every(c => document.documentElement.classList.contains(c))", timeout=3000) is not None,
            "Use applies a layout")
        f.check(w, wait_var(page, "--chat-avatar", "48px") and wait_var(page, "--avatar-ratio", "1"), "with its pictures")
        new_reply(s, ids)
        user = page.locator("article.msg.user").first
        body = user.locator(".body")
        f.check(w, user.evaluate("e => getComputedStyle(e).flexDirection") == "row-reverse", "your messages are on the right")
        xs = user.locator("header .actions").evaluate("e => [e.querySelector('button[aria-label=Edit]'), e.querySelector('button[aria-haspopup=menu]')].map(b => b.getBoundingClientRect().left)")
        f.check(w, xs[1] < xs[0], f"their buttons mirrored, the menu first ({xs})")
        f.check(w, body.evaluate("e => getComputedStyle(e).boxShadow") != "none", "in bubbles with borders")
        side = page.locator("article.msg.char .msg-side").last
        boxes = side.evaluate("""e => [e, e.querySelector('.avatar')].map(x => { const r = x.getBoundingClientRect();
            return [r.left, r.right, r.top, r.bottom].map(Math.round); })""")
        (s_l, s_r, s_t, s_b), (a_l, a_r, a_t, a_b) = boxes
        f.check(w, (s_l, s_r, s_t) == (a_l, a_r, a_t) and s_b > a_b and side.locator(".msg-stats").count() == 1
                and side.evaluate("e => getComputedStyle(e).boxShadow") != "none",
                f"the avatar is in a bubble no wider than it, reaching down over the stats ({boxes})")
        avatar = page.locator("article.msg .avatar").first.bounding_box()
        f.check(w, round(avatar["width"]) == 48 and round(avatar["height"]) == 48, f"with square avatars ({avatar})")
        s.shot("chat-bubbles", whole=False)
        # Bubbles as tall as the avatar beside them, or as their text.
        heights = page.locator("article.msg.user").first.evaluate("""e => {
            const h = document.documentElement, measure = () =>
                [e.querySelector('.body'), e.querySelector('.msg-side')].map(x => Math.round(x.getBoundingClientRect().height));
            const tall = measure(); h.classList.add('short-bubbles'); const short = measure(); h.classList.remove('short-bubbles');
            return [tall, short]; }""")
        (tall_body, tall_side), (short_body, short_side) = heights
        f.check(w, tall_body == tall_side and short_body < short_side,
                f"bubbles are as tall as the avatar, or as their text ({heights})")
        # Rows with borders and no space between: the lines overlap into one.
        rows = page.evaluate("""() => { const h = document.documentElement;
            h.classList.remove('bubbles'); h.style.setProperty('--message-gap', '0px');
            const [a, b] = [...document.querySelectorAll('article.msg')].slice(-2).map(e => e.getBoundingClientRect());
            const shadow = getComputedStyle(document.querySelector('article.msg')).boxShadow;
            h.classList.add('bubbles'); h.style.removeProperty('--message-gap');
            return [Math.round(b.top - a.bottom), shadow]; }""")
        f.check(w, rows[0] == -1 and rows[1].count("inset") == 2, f"rows' borders are above and below, one line where they meet ({rows})")

        # A copy, changed: shown while it's edited.
        s.goto("/layouts")
        row("Bubbles").locator("button[title=Copy]").click()
        page.wait_for_url("**/layouts/*", timeout=5000)
        f.check(w, appears(page.locator("h2", has_text="Avatars")), "avatars are called avatars")
        page.locator(".segmented[aria-label=\"Bubbles' width\"] button", has_text="Full").click()
        f.check(w, page.wait_for_function("document.documentElement.classList.contains('wide-bubbles')", timeout=3000) is not None,
                "bubbles can be as wide as there's room")
        page.locator(".segmented[aria-label=\"Bubbles' height\"] button", has_text="Fit text").click()
        f.check(w, page.wait_for_function("document.documentElement.classList.contains('short-bubbles')", timeout=3000) is not None,
                "and as tall as their text")
        names = page.evaluate("""() => [...document.querySelectorAll('.look-setting .option-text')].map(e => {
            const c = getComputedStyle(e.firstElementChild || e); return c.fontSize + ' ' + c.color; })""")
        f.check(w, len(set(names)) == 1, f"every setting's name looks the same, whatever its control ({set(names)})")
        page.locator(".segmented[aria-label='Message style'] button", has_text="Rows").click()
        f.check(w, page.wait_for_function("!document.documentElement.classList.contains('bubbles')", timeout=3000) is not None,
                "a layout is shown while it's edited")
        page.locator("label.look-setting", has_text="Borders").locator("input[type=checkbox]").uncheck()
        f.check(w, page.wait_for_function("!document.documentElement.classList.contains('message-borders')", timeout=3000) is not None,
                "borders can be turned off")
        page.locator(".look-number input[aria-label='Space between messages as a number']").fill("20")
        page.locator(".look-number input[aria-label='Space between messages as a number']").press("Enter")
        f.check(w, wait_var(page, "--message-gap", "20px"), "the space between messages can be set")
        page.locator("label.look-setting", has_text="Full-width chat").locator("input[type=checkbox]").check()
        f.check(w, wait_var(page, "--chat-width", "none"), "the chat can be as wide as there's room")
        page.locator(".segmented button", has_text="Portrait").click()
        page.locator(".look-number input[aria-label='Size as a number']").fill("64")
        page.locator(".look-number input[aria-label='Size as a number']").press("Enter")
        f.check(w, wait_var(page, "--chat-avatar", "64px") and wait_var(page, "--avatar-ratio", "2 / 3"), "and the avatars changed")
        has_class = lambda c, on=True: page.wait_for_function(
            f"document.documentElement.classList.contains('{c}') === {'true' if on else 'false'}", timeout=3000) is not None
        setting = lambda label: page.locator("label.look-setting", has=page.locator(".option-text > span:first-child", has_text=label)).locator("input[type=checkbox]")
        setting("Details under avatars").uncheck()
        setting("Show chat avatars").uncheck()
        f.check(w, has_class("hide-avatar") and page.locator(".look-number input[aria-label='Size as a number']").count() == 0
                and setting("Details under avatars").count() == 0,
                "avatars can be hidden in the chat, and their options go with them")
        wait_saved(page)
        mine = page.url.rsplit("/", 1)[1]
        saved = api.get(f"/api/layouts/{mine}").json()
        f.check(w, not saved["bubbles"] and saved["chat_width"] is None and saved["avatar_size"] == 64
                and saved["message_gap"] == 20 and saved["bubble_width"] == "full" and saved["bubble_height"] == "text"
                and not saved["borders"]
                and not saved["chat_avatars"] and not saved["details_under_avatar"], f"it's saved as it's edited ({saved})")
        s.shot("layout-editor")
        page.locator(".page-head a[title=Back]").click()
        f.check(w, page.wait_for_function("document.documentElement.classList.contains('bubbles')", timeout=3000) is not None,
                "leaving it goes back to the one in use")
        f.check(w, row("Bubbles (copy)").locator(".look-text", has_text="Built in").count() == 0, "changed ones don't")
        # In a chat.
        row("Bubbles (copy)").locator("button", has_text="Use").click()
        f.check(w, has_class("hide-avatar"), "the changed one is used")
        s.goto(f"/chat/{ids['chat']}")
        msg = page.locator("article.msg").last
        page.wait_for_selector("article.msg .msg-stats")
        foot = msg.locator(".body > .msg-foot")
        f.check(w, not msg.locator(".msg-side").is_visible() and not page.locator(".composer-avatar").is_visible(),
                "without avatars, there's no column beside messages")
        boxes = foot.evaluate("""e => [e.querySelector('.msg-stats'), e.querySelector('.swipes')].map(x => {
            const r = x.getBoundingClientRect(); return [r.left, r.right, r.bottom].map(Math.round); })""")
        (st_l, st_r, st_y), (sw_l, sw_r, sw_y) = boxes
        stats_flow = foot.locator(".msg-stats").evaluate("e => getComputedStyle(e).flexDirection")
        edge = round(msg.bounding_box()["y"] + msg.bounding_box()["height"])
        f.check(w, st_r < sw_l and st_y == sw_y and 0 < edge - st_y <= 8 and stats_flow == "row",
                f"the stats go under the message in a line, across from the swipes, near its edge ({boxes}, {edge}, {stats_flow})")
        mine = page.locator("article.msg.user .body > .msg-foot:has(.msg-stats > *)").last
        if mine.count():
            flow = mine.evaluate("e => getComputedStyle(e).flexDirection")
            f.check(w, flow == "row-reverse", f"mirrored on your messages on the right ({flow})")
        msg.locator("header").evaluate("e => e.scrollIntoView({block: 'center'})")
        s.shot("chat-no-avatars", whole=False)
        s.goto("/layouts")
        row("Bubbles").locator("button", has_text="Use").click()
        f.check(w, has_class("hide-avatar", False), "and the other again")
        # With avatars, a message's details under its avatar, or under it.
        for name, beside in [("Bubbles", True), ("Chat App", False)]:
            if name != "Bubbles":  # in use already
                row(name).locator("button", has_text="Use").click()
                row(name).locator("button", has_text="Use").wait_for(state="detached", timeout=5000)
            go(page, f"/chat/{ids['chat']}")  # no reload: the choice is still being saved
            page.wait_for_selector("article.msg .msg-stats")
            msg = page.locator("article.msg").last
            where = [msg.locator(p).count() for p in (".msg-side .msg-stats", ".msg-foot .msg-stats")]
            f.check(w, msg.locator(".msg-side").is_visible() and where == ([1, 0] if beside else [0, 1]),
                    f"{name}: the details {'under the avatar' if beside else 'under the message'} ({where})")
            if not beside:
                # Yours and theirs, in a theme that blurs behind them too.
                chat = api.post("/api/chats", data={"characters": [ids["aki"]]}).json()
                go(page, f"/chat/{chat['id']}")
                page.locator(".composer textarea").fill("Just testing.")
                send_menu(page, "Post")
                page.locator("article.msg.user").wait_for()
                settings = api.get("/api/settings").json()
                api.put("/api/settings", data={**settings, "theme_id": "00000000-0000-0000-0000-000000000002"})
                page.wait_for_function("document.documentElement.classList.contains('blurred')", timeout=5000)
                sides = page.locator("article.msg .msg-side").evaluate_all("""es => es.map(e => {
                    const s = getComputedStyle(e), a = e.querySelector('.avatar').getBoundingClientRect();
                    return [Math.round(e.getBoundingClientRect().height - a.height), s.backgroundColor, s.boxShadow,
                        getComputedStyle(e, '::before').content]; })""")
                f.check(w, page.locator("article.msg.user .msg-side").count() > 0
                        and all(x == [0, "rgba(0, 0, 0, 0)", "none", "none"] for x in sides),
                        f"{name}: nothing under the avatar, nor behind it ({sides})")
                api.put("/api/settings", data={**settings, "theme_id": None})
            go(page, "/layouts")
            if not beside:
                api.delete(f"/api/chats/{chat['id']}")
        row("Bubbles").locator("button", has_text="Use").click()
        s.shot("layouts", whole=False)
        s.no_errors("layouts")
    finally:
        settings = api.get("/api/settings").json()
        api.put("/api/settings", data={**settings, "layout_id": None})
        for l in api.get("/api/layouts").json():
            if l["name"] not in ("Rows", "Bubbles"):
                api.delete(f"/api/layouts/{l['id']}")


def check_message_settings(s, ids):
    print(f"- {s.name} message settings")
    page, f, w = s.page, s.failures, s.where("message settings")
    api = s.context.request
    try:
        s.goto("/settings")
        setting = lambda label: page.locator("label.look-setting", has=page.locator(".option-text > span:first-child", has_text=label)).locator("input[type=checkbox]")
        setting("Tokens").uncheck()
        setting("Swipe number on all messages").check()
        # An action dragged above the line becomes a button.
        actions = page.locator(".action-order")
        names = lambda: [t.strip() for t in actions.locator(".action-row").all_inner_texts()]
        f.check(w, names()[0] == "Edit" and names()[1].startswith("Below"), f"Edit is a button to begin with ({names()})")
        grip = actions.locator(".action-row", has_text="Branch from here").locator(".handle")
        grip.scroll_into_view_if_needed()
        top = actions.locator(".action-row").first.bounding_box()
        drag(page, grip, top["y"] + 4)
        page.mouse.up()
        f.check(w, page.wait_for_function(
            "document.querySelector('.action-order .action-row').textContent.includes('Branch')", timeout=3000) is not None,
            f"actions can be reordered across the line ({names()})")
        wait_saved(page)
        m = api.get("/api/settings").json()["messages"]
        f.check(w, m["buttons"] == ["branch", "edit"] and "branch" not in m["menu"] and m["hidden"] == ["tokens"],
                f"they're saved in the settings ({m})")
        s.shot("message-settings")

        s.goto(f"/chat/{ids['chat']}")
        page.wait_for_selector("article.msg .msg-stats")
        msg = page.locator("article.msg").last
        f.check(w, appears(msg.locator(".actions button[aria-label='Branch from here']"))
                and msg.locator(".actions button[aria-label=Edit]").count() == 1, "the buttons are on messages")
        f.check(w, page.locator(".msg-stats span[title$=tokens]").count() == 0
                and msg.locator(".msg-stats span", has_text="#").count() == 1, "hidden details aren't shown")
        # Swipe counts where the arrows aren't: at the bottom, as the arrows are.
        counted = page.locator("article.msg:not(:last-child) .swipes .swipe-count")
        f.check(w, counted.count() == page.locator("article.msg:not(:last-child) .swipes").count(),
                f"earlier messages show only their swipe count ({counted.count()})")
        counts = page.evaluate("""() => [...document.querySelectorAll('article.msg:not(:last-child)')].map(m =>
            [m.classList.contains('char'), m.querySelector('.swipe-count')?.textContent.trim() ?? null])""")
        f.check(w, all(n is not None for c, n in counts if c) and not any(n and n.endswith("/1") for c, n in counts if not c),
                f"on every reply, even 1/1; on yours only with more than one ({counts})")
        gaps = page.evaluate("""() => [...document.querySelectorAll('article.msg .swipes')].map(s => {
            const body = s.closest('.body'), pad = parseFloat(getComputedStyle(body).paddingBottom);
            return Math.round(body.getBoundingClientRect().bottom - pad - s.getBoundingClientRect().bottom); })""")
        # Each the same: out a little past the text's edge, toward the message's.
        f.check(w, gaps and len(set(gaps)) == 1 and gaps[0] < 0,
                f"swipes sit at the bottom of their message, however tall ({gaps})")
        # With nothing under the avatars, bubbles have no column bubble.
        settings = api.get("/api/settings").json()
        settings["messages"]["hidden"] = ["number", "tokens", "timer"]
        settings["layout_id"] = "00000000-0000-0000-0000-000000000001"
        api.put("/api/settings", data=settings)
        f.check(w, page.wait_for_function("""() => {
            const side = [...document.querySelectorAll('article.msg .msg-side')].pop();
            return document.documentElement.classList.contains('bubbles') && !side.querySelector('.msg-stats > *')
                && getComputedStyle(side).paddingBottom === '0px' && getComputedStyle(side).boxShadow === 'none'; }""",
            timeout=5000) is not None, "with nothing under the avatars, bubbles show just the avatar")
        s.no_errors("message settings")
    finally:
        settings = api.get("/api/settings").json()
        settings.pop("messages", None)
        api.put("/api/settings", data={**settings, "layout_id": None})


def check_reasoning(s, ids):
    print(f"- {s.name} reasoning")
    page, f, w = s.page, s.failures, s.where("reasoning")
    chat = s.context.request.post("/api/chats", data={"characters": [ids["aki"]]}).json()["id"]
    s.goto(f"/chat/{chat}")
    page.locator(".composer textarea").fill("Which road? think it over")
    page.locator(".composer button[type=submit]").click()
    block = page.locator(".msg.streaming details.reasoning")
    f.check(w, appears(block), "a reply's reasoning shows as it's written")
    f.check(w, not block.evaluate("e => e.open"), "folded: it doesn't open on its own")
    block.locator("summary").click()
    page.wait_for_function("document.querySelector('.msg.streaming .body > .text')", timeout=10_000)
    title = block.locator("summary").inner_text()
    f.check(w, title.startswith("Reasoned for "), f"once the reply starts, it says how long it took ({title!r})")
    page.wait_for_selector(".composer button[type=submit]", timeout=20_000)
    saved = page.locator("article.msg").last.locator("details.reasoning")
    f.check(w, saved.evaluate("e => e.open"), "opened, it stays open when the reply is done")
    f.check(w, saved.locator("summary").inner_text() == title, "and keeps its time")
    # Continued, it reasons again: in a paragraph of its own, and the block
    # stays open.
    page.locator("article.msg").last.locator("button[title^='Continue']").click()
    page.wait_for_selector(".composer button[type=submit]", state="detached", timeout=10_000)
    block = page.locator("article.msg").last.locator("details.reasoning")
    f.check(w, block.evaluate("e => e.open"), "continuing keeps it open")
    page.wait_for_selector(".composer button[type=submit]", timeout=20_000)
    saved = page.locator("article.msg").last.locator("details.reasoning")
    paragraphs = saved.locator(".text p").count()
    f.check(w, saved.evaluate("e => e.open") and paragraphs == 2,
            f"the new reasoning starts a paragraph, and it's still open ({paragraphs} paragraphs)")
    s.goto(f"/chat/{chat}")
    saved = page.locator("article.msg").last.locator("details.reasoning")
    f.check(w, not saved.evaluate("e => e.open") and saved.locator("summary").inner_text().startswith("Reasoned for "),
            "a saved reply's reasoning starts folded, with its time")
    s.no_errors("reasoning")


def rgb(hex):
    return tuple(int(hex[i:i + 2], 16) for i in (1, 3, 5))


def check_theme_gallery(s, ids):
    """A chat in each built-in theme (with bubbles, a picture to show through), to look at."""
    print(f"- {s.name} theme gallery")
    page, f, w = s.page, s.failures, s.where("theme gallery")
    api = s.context.request
    try:
        themes = api.get("/api/themes").json()
        f.check(w, len(themes) >= 16, f"shima comes with its themes ({len(themes)})")
        for t in sorted(themes, key=lambda t: t["id"]):
            settings = api.get("/api/settings").json()
            api.put("/api/settings", data={**settings, "theme_id": t["id"], "layout_id": "00000000-0000-0000-0000-000000000001"})
            s.goto(f"/chat/{ids['chat']}")
            page.wait_for_selector("article.msg")
            page.wait_for_timeout(400)  # the colors ease in
            slug = t["name"].lower().replace(" ", "-")
            s.shot(f"theme-{slug}", whole=False)
            thumb = page.evaluate("""() => {
                const s = getComputedStyle(document.documentElement);
                return [s.getPropertyValue('--scrollbar').trim(), s.scrollbarColor];
            }""")
            f.check(w, thumb[0].startswith("#") and thumb[1].startswith("rgb"), f"{t['name']}: the scrollbars are the theme's ({thumb})")
        s.no_errors("theme gallery")
    finally:
        settings = api.get("/api/settings").json()
        api.put("/api/settings", data={**settings, "theme_id": None, "layout_id": None})


def check_layout_gallery(s, ids):
    """A chat in each built-in layout, to look at."""
    print(f"- {s.name} layout gallery")
    page, f, w = s.page, s.failures, s.where("layout gallery")
    api = s.context.request
    try:
        layouts = api.get("/api/layouts").json()
        f.check(w, len(layouts) >= 9, f"shima comes with its layouts ({len(layouts)})")
        for l in sorted(layouts, key=lambda l: l["id"]):
            settings = api.get("/api/settings").json()
            api.put("/api/settings", data={**settings, "layout_id": l["id"]})
            s.goto(f"/chat/{ids['chat']}")
            page.wait_for_selector("article.msg")
            page.wait_for_timeout(300)
            s.shot("layout-" + l["name"].lower().replace(" ", "-"), whole=False)
        s.no_errors("layout gallery")
    finally:
        settings = api.get("/api/settings").json()
        api.put("/api/settings", data={**settings, "layout_id": None})


def check_logs(s, ids):
    print(f"- {s.name} logs")
    page, f, w = s.page, s.failures, s.where("logs")
    api = s.context.request
    chat = api.post("/api/chats", data={"characters": [ids["aki"]]}).json()["id"]
    wide = page.viewport_size["width"] > PHONE_BAR
    # Beside the chat, to watch a reply's request as it's answered.
    s.goto(f"/chat/{chat}/logs" if wide else f"/chat/{chat}")
    page.locator(".composer textarea").fill("Which road? think it over")
    page.locator(".composer button[type=submit]").click()
    if not wide:
        page.wait_for_selector(".composer button.danger", timeout=8000)
        s.goto("/logs")
    # Others' checks write replies too: this chat's.
    mine = lambda: next((l["id"] for l in api.get("/api/logs").json() if l["what"].get("chat_id") == chat), None)
    for _ in range(50):
        if mine():
            break
        page.wait_for_timeout(100)
    row = page.locator(f".logs a.list-item[href$='/logs/{mine()}']")
    f.check(w, appears(row) and "Reply" in row.inner_text() and "mock-large" in row.inner_text(), "a reply's request is listed")
    row.click()
    text = page.locator("section", has=page.locator("h2", has_text="Response")).locator("pre.log-text")
    if wide:
        f.check(w, appears(page.locator(".log-facts .tag", has_text="Running")), "while it's answered")
        text.wait_for(timeout=5000)
        before = len(text.inner_text())
        page.wait_for_timeout(600)
        f.check(w, len(text.inner_text()) > before, f"its response grows as it comes ({before} → {len(text.inner_text())})")
    f.check(w, appears(page.locator(".log-facts .tag.ok", has_text="200"), timeout=20_000), "then it's done")
    f.check(w, page.locator(".log-facts .tag", has_text="Streamed").count() == 1
            and text.inner_text().strip().endswith("data: [DONE]") and 'data: {"choices"' in text.inner_text(),
            "the stream is shown as it came")
    request = page.locator("section", has=page.locator("h2", has_text="Request"))
    user = request.locator(".part", has=page.locator(".tag.role-user")).last
    f.check(w, "Which road?" in user.inner_text() and request.locator(".part .tag.role-system").count() > 0
            and request.locator(".log-settings dt", has_text="model").count() == 1,
            "the request's messages, and what else it set")
    s.shot("log-messages", whole=False)
    request.locator(".segmented button", has_text="JSON").click()
    json_text = request.locator("pre.log-text")
    f.check(w, json_text.is_visible() and '"messages": [' in json_text.inner_text() and "sk-" not in json_text.inner_text(),
            "and as it was sent")
    s.shot("log-reply", whole=False)
    log_id = mine()
    s.goto(f"/logs/{log_id}")
    f.check(w, appears(request.locator(".segmented button[aria-pressed=true]", has_text="JSON")), "JSON stays chosen")
    request.locator(".segmented button", has_text="Messages").click()
    # Its chat opens with the log beside it (on a phone, on its own).
    page.locator(".log-where a", has_text="the chat").click()
    want = f"/chat/{chat}/logs/{log_id}" if wide else f"/chat/{chat}"
    f.check(w, page.wait_for_function(f"location.pathname === '{want}'", timeout=3000) is not None
            and appears(page.locator("article.msg")), f"the chat opens, the log kept beside it ({want})")

    # A connection test: its response in one piece.
    mock = next(c for c in api.get("/api/connections").json() if c["name"] == "Mock")
    before = {l["id"] for l in api.get("/api/logs").json()}
    api.post(f"/api/connections/{mock['id']}/test")
    test = next(l["id"] for l in api.get("/api/logs").json()
                if l["id"] not in before and l["what"]["kind"] == "connection_test")
    s.goto("/logs")
    row = page.locator(f".logs a.list-item[href$='/logs/{test}']")
    f.check(w, appears(row), "a connection test's request is listed too")
    s.shot("logs", whole=False)
    row.click()
    f.check(w, appears(page.locator(".log-facts .tag", has_text="In one piece")), "its response came in one piece")
    body = page.locator("section", has=page.locator("h2", has_text="Response")).locator("pre.log-text")
    f.check(w, '"content": "Hello there!"' in body.inner_text(), f"shown laid out ({body.inner_text()[:80]})")
    s.shot("log-test", whole=False)
    s.no_errors("logs")


def check_clock_skew(s, ids):
    print(f"- {s.name} timers with the browser's clock off")
    page, f, w = s.page, s.failures, s.where("clock skew")
    # This browser's clock is 40 seconds ahead of the server's.
    page.add_init_script("(() => { const real = Date.now; Date.now = () => real() + 40000; })()")
    chat = s.context.request.post("/api/chats", data={"characters": [ids["aki"]]}).json()["id"]
    s.goto(f"/chat/{chat}")
    page.locator(".composer textarea").fill("Which road?")
    page.locator(".composer button[type=submit]").click()
    timer = page.locator(".msg.streaming .msg-stats span[title='How long it took to write']")
    timer.wait_for(timeout=5000)
    seconds = float(timer.inner_text().rstrip("s"))
    f.check(w, seconds < 5, f"a reply's timer starts from 0, by the server's clock ({seconds}s)")
    page.wait_for_selector(".composer button[type=submit]", timeout=20_000)


def swipe_count(page):
    return page.evaluate("() => document.querySelector('article.msg:last-of-type .swipe-count')?.textContent.trim()")


def wait_count(page, text, timeout=20_000):
    page.wait_for_function("t => document.querySelector('article.msg:last-of-type .swipe-count')?.textContent.trim() === t",
                           arg=text, timeout=timeout)
    page.wait_for_selector(".composer button[type=submit]", timeout=20_000)
    return True


def new_reply(s, ids):
    """A new chat with Aki, with a reply to swipe."""
    page = s.page
    chat = s.context.request.post("/api/chats", data={"characters": [ids["aki"]]}).json()["id"]
    s.goto(f"/chat/{chat}")
    page.locator(".composer textarea").fill("Which road?")
    page.locator(".composer button[type=submit]").click()
    page.wait_for_selector(".composer button.danger", timeout=8000)
    page.wait_for_selector(".composer button[type=submit]", timeout=20_000)
    page.wait_for_timeout(300)


def check_authors_note(s, ids):
    print(f"- {s.name} author's note")
    page, f, w, api = s.page, s.failures, s.where("author's note"), s.context.request
    chat = api.post("/api/chats", data={"characters": [ids["aki"]]}).json()["id"]
    s.goto(f"/chat/{chat}/details")
    box = page.locator(".authors-note")
    text = box.locator("textarea")
    height = lambda: text.evaluate("e => e.offsetHeight")
    small = height()
    text.fill("{{char}} is tired.")
    f.check(w, small < 50 and height() > 2 * small, f"empty, it's small until something's typed ({small}, {height()})")
    f.check(w, appears(box.locator(".field-foot", has_text="token")), "it counts the note's tokens")
    wait_saved(page)
    parts = lambda: api.post(f"/api/chats/{chat}/prompt", data={}).json()["parts"]
    at = lambda ps: next((i for i, p in enumerate(ps) if p["source"]["kind"] == "authors_note"), None)
    first = lambda ps: next(i for i, p in enumerate(ps) if p["source"]["kind"] == "history")
    ps = parts()
    f.check(w, at(ps) is not None and ps[at(ps)]["content"] == "Aki is tired." and ps[at(ps)]["role"] == "system",
            "it's in the prompt, its macros filled in")
    box.locator("input[aria-label=Depth]").fill("0")
    box.locator("input[aria-label=Depth]").press("Enter")
    box.locator("select").last.select_option("user")
    page.wait_for_timeout(100)
    wait_saved(page)
    ps = parts()
    f.check(w, at(ps) > first(ps) and ps[at(ps)]["role"] == "user", "at depth 0 it's after the last message, as the role picked")
    s.shot("authors-note")
    s.layout("author's note")
    box.locator("select").first.select_option("before_prompt")
    page.wait_for_timeout(100)
    wait_saved(page)
    f.check(w, at(parts()) == 0, "before the main prompt it comes first")
    f.check(w, box.locator("input[aria-label=Depth]").count() == 0, "and has no depth to set")
    box.locator("select").first.select_option("after_prompt")
    page.wait_for_timeout(100)
    wait_saved(page)
    ps = parts()
    # (The test preset has blocks inside the chat, deeper than it is long.)
    f.check(w, 0 < at(ps) < first(ps), "after the main prompt it's before the messages")

    # The same chat elsewhere follows along, and a reply waits for the save.
    other = s.context.new_page()
    other.goto(f"{BASE}/chat/{chat}/details")
    other.locator(".authors-note textarea").wait_for()
    f.check(w, other.locator(".authors-note textarea").input_value() == "{{char}} is tired.", "it's kept")
    text.fill("{{char}} is wide awake.")
    other.wait_for_function("document.querySelector('.authors-note textarea').value === '{{char}} is wide awake.'", timeout=5000)
    f.check(w, True, "a change shows up in another tab")
    other.close()
    # Left right after typing, it's still saved.
    text.fill("Last words.")
    page.locator(".side-panel .panel-close").click()
    page.wait_for_timeout(500)
    f.check(w, parts()[at(parts())]["content"] == "Last words.", "closing the details keeps what was just typed")
    s.no_errors("author's note")


def check_swipe_keys(s, ids):
    if s.page.viewport_size["width"] <= PHONE_BAR:
        return
    print(f"- {s.name} swiping with the arrow keys")
    page, f, w = s.page, s.failures, s.where("swipe keys")
    new_reply(s, ids)
    page.locator(".composer textarea").focus()
    page.keyboard.press("Control+ArrowRight")
    page.wait_for_timeout(500)
    f.check(w, swipe_count(page) == "1/1", "while typing, the arrow keys are the text box's")
    in_box = "document.activeElement === document.querySelector('.composer textarea')"
    page.locator(".composer textarea").fill("Half a thought")
    page.keyboard.press("Escape")
    f.check(w, page.evaluate("document.activeElement === document.body"), "Escape leaves the message box")
    page.keyboard.press("Tab")
    f.check(w, page.evaluate(in_box) and page.locator(".composer textarea").input_value() == "Half a thought",
            "Tab goes back to it, its text kept")
    page.keyboard.press("Tab")
    f.check(w, not page.evaluate(in_box), "from the message box, Tab moves on as usual")
    page.locator(".composer textarea").fill("")
    page.keyboard.press("Escape")
    page.evaluate("""() => { window.__counts = [];
        new MutationObserver(() => { const t = document.querySelector('article.msg:last-of-type .swipe-count')?.textContent.trim();
            if (t && window.__counts.at(-1) !== t) window.__counts.push(t); })
          .observe(document.querySelector('.messages'), {subtree: true, childList: true, characterData: true}); }""")
    page.keyboard.press("Control+ArrowRight")
    f.check(w, wait_count(page, "2/2"), "Ctrl+Right writes a new swipe")
    counts = page.evaluate("window.__counts")
    f.check(w, "2/1" in counts and counts.index("2/1") < counts.index("2/2"),
            f"while it's on its way, it's numbered after the others; it counts once it arrives ({counts})")
    page.keyboard.press("ArrowLeft")
    f.check(w, wait_count(page, "1/2"), "Left shows the swipe before")
    f.check(w, appears(page.locator("article.msg").last.locator(".msg-content.slide-from-left")), "which slides in from the left")
    page.keyboard.press("ArrowRight")
    f.check(w, wait_count(page, "2/2"), "Right shows the next one")
    f.check(w, appears(page.locator("article.msg").last.locator(".msg-content.slide-from-right")), "which slides in from the right")
    page.keyboard.press("ArrowRight")
    page.wait_for_timeout(500)
    f.check(w, swipe_count(page) == "2/2" and page.locator(".composer button.danger").count() == 0,
            "Right past the last swipe doesn't write a new one")
    length = len(page.locator("article.msg").last.inner_text())
    page.keyboard.press("Shift+ArrowRight")
    page.wait_for_selector(".composer button.danger", timeout=8000)
    page.wait_for_selector(".composer button[type=submit]", timeout=20_000)
    page.wait_for_timeout(300)
    f.check(w, len(page.locator("article.msg").last.inner_text()) > length and swipe_count(page) == "2/2",
            "Shift+Right continues the reply")
    # Quick presses: each goes on from the last, and slides in faster.
    page.keyboard.press("Control+ArrowRight")
    f.check(w, wait_count(page, "3/3"), "another swipe")
    page.keyboard.press("ArrowLeft")
    page.keyboard.press("ArrowLeft")
    f.check(w, wait_count(page, "1/3"), "two quick Lefts go back two")
    f.check(w, appears(page.locator("article.msg").last.locator(".msg-content.quick")), "the second sliding in quicker")
    page.keyboard.press("ArrowRight")
    f.check(w, wait_count(page, "2/3"), "and Right comes back")
    # Quick Left, Right, Left: each shown in turn, and the server's answers
    # to the ones before don't step it back.
    page.evaluate("window.__counts = []")
    for key in ["ArrowLeft", "ArrowRight", "ArrowLeft"]:
        page.keyboard.press(key)
    page.wait_for_timeout(500)
    counts = page.evaluate("window.__counts")
    f.check(w, swipe_count(page) == "1/3" and counts == ["1/3", "2/3", "1/3"],
            f"quick Left, Right, Left show each in turn and end on the right one ({counts})")
    page.keyboard.press("ArrowRight")
    f.check(w, wait_count(page, "2/3"), "Right again")
    # Edited and left, it doesn't slide in again.
    last = page.locator("article.msg").last
    last.locator("button[title=Edit]").click()
    last.locator("button", has_text="Cancel").click()
    page.wait_for_timeout(100)
    f.check(w, page.locator("article.msg").last.locator(".msg-content[class*=slide]").count() == 0,
            "a message edited and left doesn't slide in again")
    page.locator("article.msg").last.locator(".swipe-count").click()
    page.locator(".modal").wait_for()
    page.keyboard.press("ArrowLeft")
    page.wait_for_timeout(400)
    f.check(w, page.locator(".modal .swipe-item.shown").count() == 1 and
            page.locator(".modal .swipe-item").nth(1).evaluate("e => e.classList.contains('shown')"),
            "with a dialog open, the keys aren't the chat's")
    s.no_errors("swipe keys")


TOUCH_JS = """([dx, dy, end]) => {
  const el = [...document.querySelectorAll('article.msg')].pop().querySelector('.msg-content');
  const r = el.getBoundingClientRect();
  const x = r.left + r.width / 2, y = r.top + Math.min(r.height / 2, 20);
  const touch = (cx, cy) => new Touch({identifier: 1, target: el, clientX: cx, clientY: cy});
  const start = touch(x, y), half = touch(x + dx / 2, y + dy / 2), last = touch(x + dx, y + dy);
  el.dispatchEvent(new TouchEvent('touchstart', {bubbles: true, cancelable: true, touches: [start], changedTouches: [start]}));
  el.dispatchEvent(new TouchEvent('touchmove', {bubbles: true, cancelable: true, touches: [half], changedTouches: [half]}));
  const move = new TouchEvent('touchmove', {bubbles: true, cancelable: true, touches: [last], changedTouches: [last]});
  el.dispatchEvent(move);
  const moved = el.style.transform;
  window.__heldScroll = move.defaultPrevented && getComputedStyle(document.querySelector('.messages')).overflowY === 'hidden';
  if (end) el.dispatchEvent(new TouchEvent('touchend', {bubbles: true, cancelable: true, touches: [], changedTouches: [last]}));
  return moved;
}"""


def check_touch_swipe(s, ids):
    if s.page.viewport_size["width"] > PHONE_BAR:
        return
    print(f"- {s.name} swiping with a finger")
    page, f, w = s.page, s.failures, s.where("touch swipe")
    new_reply(s, ids)
    swipe = lambda dx, dy=0, end=True: page.evaluate(TOUCH_JS, [dx, dy, end])
    moved = swipe(-50, 0, False)
    f.check(w, moved == "translateX(-50px)", f"the text follows the finger ({moved!r})")
    f.check(w, page.evaluate("window.__heldScroll"), "and the chat doesn't scroll meanwhile")
    page.evaluate("""() => { const el = [...document.querySelectorAll('article.msg')].pop().querySelector('.msg-content');
        el.dispatchEvent(new TouchEvent('touchcancel', {bubbles: true})); }""")
    page.wait_for_timeout(300)
    f.check(w, page.evaluate("() => [...document.querySelectorAll('article.msg')].pop().querySelector('.msg-content').style.transform")
            == "translateX(0px)", "and goes back if the swipe doesn't happen")
    moved = swipe(60, 0, False)
    f.check(w, moved == "translateX(15px)", f"with nothing that way it gives only a little ({moved!r})")
    page.evaluate("""() => { const el = [...document.querySelectorAll('article.msg')].pop().querySelector('.msg-content');
        el.dispatchEvent(new TouchEvent('touchcancel', {bubbles: true})); }""")
    swipe(-120)
    f.check(w, wait_count(page, "2/2"), "swiping left past the last swipe writes a new one")
    swipe(120)
    f.check(w, wait_count(page, "1/2"), "swiping right shows the one before")
    swipe(-120)
    f.check(w, wait_count(page, "2/2"), "swiping left the next")
    swipe(-40, 120)
    page.wait_for_timeout(500)
    f.check(w, swipe_count(page) == "2/2" and page.locator(".composer button.danger").count() == 0,
            "scrolling up and down isn't swiping")
    f.check(w, page.evaluate("getComputedStyle(document.querySelector('.messages')).overflowY") == "auto",
            "and the chat scrolls again once let go")
    f.check(w, page.evaluate("() => { const m = document.querySelector('.messages'); return m.scrollWidth <= m.clientWidth; }"),
            "nothing sticks out sideways")
    s.shot("touch-swipe", whole=False)
    s.no_errors("touch swipe")



# The "Fix summaries" button in a chat's details.
FIX = "[...document.querySelectorAll('.summaries button')].find(b => b.textContent.includes('Fix summaries'))"


def card_png(name, extensions=None):
    """A character card: a PNG with the card in a `chara` text chunk."""
    import base64
    card = {"spec": "chara_card_v2", "spec_version": "2.0",
            "data": {"name": name, "description": f"{name}, from SillyTavern.", "first_mes": "Hello.",
                     "extensions": extensions or {}}}
    text = b"chara\x00" + base64.b64encode(json.dumps(card).encode())
    chunk = struct.pack(">I", len(text)) + b"tEXt" + text + struct.pack(">I", zlib.crc32(b"tEXt" + text) & 0xFFFFFFFF)
    image = png(8, 8, (90, 140, 200))
    return image[:-12] + chunk + image[-12:]


def st_folder():
    """SillyTavern's own folder, as on disk: Aki's card (Aki is already
    here), two new characters in a group, a lorebook, a chat with a hidden
    message, and two chats whose card is missing."""
    root = Path(tempfile.mkdtemp(prefix="shima-st-folder-")) / "SillyTavern"
    user = root / "data" / "default-user"
    lines = lambda *items: "\n".join(json.dumps(i) for i in items)
    files = {
        "settings.json": json.dumps({"power_user": {"personas": {"mo.png": "Mo"}}}),
        "characters/Aki.png": card_png("Aki"),
        "characters/Wren.png": card_png("Wren", {"depth_prompt": {"prompt": "Wren never lies.", "depth": 4}}),
        "characters/Fen.png": card_png("Fen"),
        "worlds/Docks.json": json.dumps({"entries": {"0": {"key": ["dock"], "content": "Ships come and go.",
                                                           "useProbability": True, "probability": 40}}}),
        "chats/Wren/Wren - 2024-01-02@15h00m00s.jsonl": lines(
            {"user_name": "Mo", "character_name": "Wren", "chat_metadata": {"note_prompt": "Keep it short.", "note_interval": 4}},
            {"name": "Wren", "is_user": False, "mes": "The tide is out.", "send_date": "2024-01-02T15:00:00.000Z"},
            {"name": "Mo", "is_user": True, "mes": "Then we walk.", "send_date": "2024-01-02T15:01:00.000Z"},
            {"name": "Mo", "is_user": True, "is_system": True, "mes": "(An aside.)", "send_date": "2024-01-02T15:02:00.000Z"}),
        "chats/Gone/Gone - 1.jsonl": lines({"user_name": "Mo", "character_name": "Nobody"},
                                           {"name": "Nobody", "is_user": False, "mes": "Hi."}),
        "chats/Lost/Lost - 1.jsonl": lines({"user_name": "Mo", "character_name": "Nobody else"},
                                           {"name": "Nobody else", "is_user": False, "mes": "Hi."}),
        "chats/Wren/Wren - unsaid.jsonl": lines({"user_name": "Mo", "character_name": "Wren"}),
        "groups/1700.json": json.dumps({"id": "1700", "name": "Harbor crew", "members": ["Wren.png", "Fen.png"],
                                        "chats": ["Harbor crew - 1"], "activation_strategy": 1}),
        "group chats/Harbor crew - 1.jsonl": lines(
            {"name": "Wren", "is_user": False, "mes": "Ropes ready.", "original_avatar": "Wren.png"},
            {"name": "Fen", "is_user": False, "mes": "Sails too.", "original_avatar": "Fen.png"}),
        "thumbnails/avatar/Wren.png": png(4, 4, (0, 0, 0)),
    }
    for path, content in files.items():
        target = user / path
        target.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(content, bytes):
            target.write_bytes(content)
        else:
            target.write_text(content, encoding="utf-8")
    (root / "node_modules" / "x").mkdir(parents=True)
    (root / "node_modules" / "x" / "index.js").write_text("// not SillyTavern's data")
    return root


def check_lists(s, ids):
    print(f"- {s.name} lists: pages, search and order")
    page, f, w = s.page, s.failures, s.where("lists")
    api = s.context.request
    made = [api.post("/api/chats", data={"characters": [ids["aki"]], "title": f"Paged {i:02}"}).json()["id"]
            for i in range(30)]
    s.goto("/?q=Paged")
    titles = page.locator("ul.list .chat-row-title .muted")
    pager = page.locator(".pager")
    pager.wait_for(timeout=5000)
    f.check(w, titles.count() == 30 and "1–30 of 30" in pager.inner_text(), f"a search finds them, all on a page ({pager.inner_text()!r})")
    f.check(w, titles.first.inner_text() == "Paged 29", "the last active first")

    pager.locator("select").select_option("25")
    page.wait_for_function("document.querySelectorAll('ul.list .chat-row-title').length === 25", timeout=5000)
    f.check(w, "1–25 of 30" in pager.inner_text(), f"25 on a page ({pager.inner_text()!r})")
    scroller = page.locator(".page").first
    scroller.evaluate("e => e.scrollTop = e.scrollHeight")
    pager.locator("button", has_text="Next").click()
    page.wait_for_function("new URLSearchParams(location.search).get('page') === '2'", timeout=5000)
    f.check(w, titles.count() == 5 and "26–30 of 30" in pager.inner_text(), "the next page, in the address")
    f.check(w, scroller.evaluate("e => e.scrollTop") == 0, "seen from its top")
    s.shot("lists-paged", whole=False)

    page.locator(".list-bar .list-sort").select_option("title")
    page.wait_for_function("!new URLSearchParams(location.search).get('page')", timeout=5000)
    f.check(w, titles.first.inner_text() == "Paged 00", "another order, from the first page")
    page.locator(".list-bar input.search").fill("paged 07")
    page.wait_for_function("document.querySelectorAll('ul.list .chat-row-title').length === 1", timeout=5000)
    f.check(w, titles.first.inner_text() == "Paged 07", "every word searched for is found")
    page.locator(".list-bar input.search").fill("paged nothing")
    page.locator(".stack", has_text="Nothing matches").first.wait_for(timeout=5000)

    # Saved: back again, it's as it was left.
    s.goto("/?q=Paged")
    pager.wait_for(timeout=5000)
    f.check(w, titles.count() == 25 and titles.first.inner_text() == "Paged 00", "the order and page size are kept")
    pager.locator("select").select_option("100")
    page.locator(".list-bar .list-sort").select_option("active")
    page.wait_for_function("document.querySelectorAll('ul.list .chat-row-title').length === 30", timeout=5000)
    for chat in made:
        api.delete(f"/api/chats/{chat}")

    # A new chat: its characters picked from a list of their own.
    before = {c["id"] for c in api.get("/api/chats").json()}
    s.goto("/")
    page.locator(".page-head button", has_text="New chat").click()
    panel = page.locator("section.new-chat")
    panel.wait_for(timeout=5000)
    f.check(w, not page.locator("ul.list.card").first.is_visible(), "the chats make way for it")
    start = panel.locator("button", has_text="Start chat")
    f.check(w, start.is_disabled() and "Pick one or more" in panel.inner_text(), "nothing to start until one is picked")
    rows = panel.locator("ul.list .list-item")
    other = next(c["name"] for c in api.get("/api/characters").json() if c["id"] != ids["aki"])
    rows.filter(has_text="Aki").first.click()
    panel.locator(".list-bar input.search").fill(other.split()[0])
    page.wait_for_function("document.querySelectorAll('section.new-chat ul.list .list-item').length === 1", timeout=5000)
    rows.first.click()
    f.check(w, panel.locator(".list-item.picked").count() == 1 and f"With Aki (leads), {other}." in panel.inner_text(),
            f"a search keeps what's picked; the first picked leads ({panel.inner_text()!r})")
    rows.first.click()
    f.check(w, "With Aki." in panel.inner_text(), "clicking again unpicks it")
    rows.first.click()
    s.shot("new-chat", whole=False)
    start.click()
    page.wait_for_url("**/chat/**", timeout=5000)
    new = [c for c in api.get("/api/chats").json() if c["id"] not in before]
    cast = [[m["character_id"] for m in c["cast"]] for c in new]
    f.check(w, len(cast) == 1 and len(cast[0]) == 2 and cast[0][0] == ids["aki"] and new[0]["id"] in page.url,
            f"it opens, with both, the first picked leading ({cast})")
    # Beside the chats list, a new chat opens with its own Details there;
    # on a phone, alone.
    want = f"/chat/{new[0]['id']}" + ("" if s.name == "phone" else "/details")
    f.check(w, page.url.endswith(want), f"a new chat opens with its Details beside it ({page.url})")

    # Deleted while open (from the list beside it, or elsewhere): it closes.
    if s.name != "phone":
        s.goto(f"/chat/{new[0]['id']}/chats")
        page.locator(".side-panel .list-item", has_text=new[0]["title"]).first.locator("button[title='Delete chat']").click()
        answer(page)
        page.wait_for_url(lambda u: new[0]["id"] not in u, timeout=5000)
        f.check(w, page.url.endswith("/"), f"deleted from the list beside it, it closes ({page.url})")
    else:
        s.goto(f"/chat/{new[0]['id']}")
        page.locator(".composer-wrap").wait_for(timeout=5000)
        api.delete(f"/api/chats/{new[0]['id']}")
        page.wait_for_url(lambda u: new[0]["id"] not in u, timeout=5000)
        f.check(w, True, "deleted elsewhere, it closes")
    for c in new:
        api.delete(f"/api/chats/{c['id']}")
    s.no_errors("lists")


def check_st_import(s, ids):
    print(f"- {s.name} import from SillyTavern")
    page, f, w = s.page, s.failures, s.where("SillyTavern import")
    api = s.context.request
    folder = st_folder()
    s.goto("/settings")
    page.locator("section", has_text="Import from SillyTavern").locator("a", has_text="Import").click()
    page.wait_for_url("**/import")
    choose = page.locator(".st-import input[type=file]")
    f.check(w, choose.evaluate("e => e.webkitdirectory"), "it asks for a folder")
    # The dialog closing with a folder chosen (the page has the focus back)
    # shows it's reading in place of the button; canceled, the button's back.
    button = page.locator(".st-import label.button", has_text="Choose the folder")
    with page.expect_file_chooser():
        button.click()
    f.check(w, button.is_visible() and page.locator(".st-import progress").count() == 0, "nothing shows while choosing")
    page.evaluate("window.dispatchEvent(new Event('focus'))")
    page.locator(".st-import", has_text="Reading the folder").wait_for(timeout=3000)
    f.check(w, not button.is_visible(), "once chosen, it's reading, in place of the button")
    choose.dispatch_event("cancel")
    button.wait_for(state="visible", timeout=3000)
    f.check(w, page.locator(".st-import progress").count() == 0, "canceled, the button is back")
    choose.set_input_files(str(folder))
    plan = page.locator(".st-import section", has=page.locator("h2", has_text="To import"))
    plan.wait_for(timeout=20000)
    text = plan.inner_text()
    f.check(w, "2 characters" in text and "1 character skipped because it's already here" in text,
            f"new characters, and the one already here ({text!r})")
    f.check(w, "Aki" in plan.text_content(), "which, by name, in a foldout")
    f.check(w, "1 chat and 1 group chat" in text and "1 lorebook" in text, f"its chats and lorebooks ({text!r})")
    f.check(w, "1 chat skipped because it has no messages" in text, f"chats without messages are skipped, and said so ({text!r})")
    notes = page.locator(".st-import section", has_text="Lost or changed").inner_text()
    f.check(w, all(t in notes for t in ["Author's notes", "Character's notes", "Entry trigger chances", "Groups"]),
            f"it says what won't come over as it was ({notes!r})")
    f.check(w, "Hidden" not in notes and "has none" not in notes, f"hidden messages come over; nothing says “has none” ({notes!r})")
    bad_section = page.locator(".st-import section", has_text="Can't import")
    reasons = bad_section.locator(".import-notes > li")
    f.check(w, reasons.count() == 1 and "2 files" in reasons.first.inner_text(),
            f"files that can't be imported for the same reason are together ({bad_section.inner_text()!r})")
    bad = bad_section.text_content()
    f.check(w, "chats/Gone/Gone - 1.jsonl" in bad and "Nobody" in bad, f"and what can't be imported, and why ({bad!r})")
    f.check(w, "thumbnails" not in bad and "node_modules" not in bad, "files it doesn't read aren't mentioned")
    s.shot("st-import-plan")
    page.locator(".st-import button", has_text="Import").first.click()
    done = page.locator(".st-import section", has=page.locator("h2", has_text=re.compile("^Imported$")))
    done.wait_for(timeout=20000)
    f.check(w, "Everything was imported." in done.inner_text(), f"everything planned is imported ({done.inner_text()!r})")
    s.shot("st-import-done", whole=False)
    chats = {c["title"]: c for c in api.get("/api/chats").json()}
    solo, group = chats.get("Wren - 2024-01-02@15h00m00s"), chats.get("Harbor crew - 1")
    f.check(w, solo and solo["message_count"] == 3 and [c["name"] for c in solo["cast"]] == ["Wren"],
            f"the chat comes with its character ({solo})")
    f.check(w, group and [c["name"] for c in group["cast"]] == ["Wren", "Fen"], f"the group chat with its group ({group})")
    names = [c["name"] for c in api.get("/api/characters").json()]
    f.check(w, names.count("Aki") == 1 and "Wren" in names, f"Aki was used, not imported again ({names})")

    # The hidden message stays hidden; the menu shows it in the prompt again,
    # and hides it.
    if solo:
        s.goto(f"/chat/{solo['id']}")
        hidden = page.locator("article.msg.hidden-msg")
        hidden.wait_for(timeout=5000)
        f.check(w, hidden.count() == 1 and "(An aside.)" in hidden.inner_text() and "Hidden" in hidden.inner_text(),
                "a hidden message is marked")
        s.shot("st-import-hidden", whole=False)
        aside = page.locator("article.msg", has_text="(An aside.)")
        for item, after in (("Show in the prompt", 0), ("Hide from the prompt", 1)):
            aside.hover()
            aside.locator("button[title='More for this message']").click()
            page.locator(".action-menu button[role=menuitem]", has_text=item).click()
            try:
                page.wait_for_function(f"document.querySelectorAll('article.msg.hidden-msg').length == {after}", timeout=5000)
                ok = True
            except Exception:
                ok = False
            f.check(w, ok, f"{item!r} from the menu works")
        s.goto("/import")

    # Again: what was imported is skipped.
    if page.locator(".st-import button", has_text="Import another folder").count():
        page.locator(".st-import button", has_text="Import another folder").click()
    page.locator(".st-import input[type=file]").set_input_files(str(folder))
    plan.wait_for(timeout=20000)
    text = plan.inner_text()
    f.check(w, "0 characters" in text and "2 chats skipped because they were imported before" in text, f"importing again skips it ({text!r})")
    page.locator(".st-import button", has_text="Cancel").click()
    page.locator(".st-import input[type=file]").wait_for(state="attached")
    shutil.rmtree(folder.parent, ignore_errors=True)
    s.no_errors("SillyTavern import")


def check_summaries(s, ids):
    print(f"- {s.name} summaries")
    page, f, w = s.page, s.failures, s.where("summaries")
    api = s.context.request
    # Its own character, with a preset that has room for a few messages,
    # and a long chat imported for it: nothing in it is summarized.
    base = api.get(f"/api/presets/{ids['preset']}").json()
    nil = "00000000-0000-0000-0000-000000000000"
    blocks = [{**b, "id": nil} for b in base["blocks"]]
    preset = api.post("/api/presets", data={
        **base, "id": nil, "name": f"Short ({s.name})", "blocks": blocks,
        "sampling": {**base["sampling"], "context_tokens": 1200, "max_tokens": 100},
        "summaries": {**base.get("summaries", {}), "max_content": 300, "max_length": 60, "max_total": 200},
    }).json()
    sumi = api.post("/api/characters", data={"name": f"Sumi {s.name}"}).json()["summary"]["id"]
    api.put(f"/api/characters/{sumi}/defaults", data={"preset_id": preset["id"]})
    lines = [{"user_name": "Mo", "character_name": "Sumi", "create_date": "2024-03-01@10h00m00s", "chat_metadata": {}}]
    for i in range(16):
        mine = i % 2 == 1
        lines.append({"name": "Mo" if mine else "Sumi", "is_user": mine, "send_date": "March 1, 2024 10:00am",
                      "mes": f"Line {i}. " + "We walked on along the road and talked about the weather. " * 5})
    chat = api.post(f"/api/chats/import?character_id={sumi}&filename=Long.jsonl",
                    data="\n".join(json.dumps(x) for x in lines), headers={"content-type": "text/plain"}).json()
    s.goto(f"/chat/{chat['id']}")
    page.wait_for_selector("article.msg")

    # The ring: in parts, marked while messages are left out with no
    # summary (an imported chat isn't summarized on its own).
    page.wait_for_selector(".context-ring.full circle.seg-messages", timeout=10000)
    f.check(w, page.locator(".context-ring circle.seg-prompt").count() == 1, "the ring shows the prompt's own part")
    warn = page.locator("button.ring-button .ring-warn")
    f.check(w, appears(warn), "a warning by the ring when the summaries need fixing")
    page.locator("button.ring-button").click()
    head = page.locator(".action-menu .prompt-breakdown")
    head.wait_for()
    text = head.inner_text()
    f.check(w, "Messages" in text and "left out with no summary" in text, f"it opens what's in the prompt ({text!r})")
    s.shot("summaries-ring", whole=False)
    page.locator(".action-menu button[role=menuitem]", has_text="Fix summaries").click()
    asked = answer(page)
    f.check(w, re.search(r"about \d+ requests?, with Mock", asked) is not None, f"fixing asks first, with what it takes ({asked!r})")

    def details(open):
        # On a phone it covers the chat, closed with its own button.
        shown = page.locator(".side-panel.open .summaries").count() > 0
        if shown and not open:
            page.locator(".side-panel a.panel-close").click()
        elif open and not shown:
            page.locator(".chat-tools a", has_text="Details").click()
        page.locator(".summaries").wait_for(state="visible" if open else "detached")

    items = page.locator(".summary-item")
    details(True)
    page.wait_for_function(f"({FIX}).disabled && !document.querySelector('.summary-status')", timeout=15000)
    f.check(w, items.count() >= 1 and "chose the mountain pass" in items.first.text_content(), "fixing writes summaries, shown in Details")
    f.check(w, items.evaluate_all("l => l.every(d => !d.open)"), "summaries are folded")
    title = items.first.locator("summary").first.inner_text()
    f.check(w, re.search(r"[\d,]+ → ≈?[\d,]+ tokens", title) is not None, f"a summary's title says what it stands in for, in tokens ({title!r})")
    items.first.locator("summary").first.click()
    f.check(w, page.locator(".summaries .warn-text").count() == 0 and warn.count() == 0, "then nothing needs fixing")
    covered = page.locator(".summaries p", has_text="messages summarized").inner_text()
    f.check(w, re.match(r"\d+ of 16 messages summarized", covered) is not None, f"it says how much is summarized ({covered!r})")
    s.shot("summaries-details", whole=False)

    # Editing changes it, with no versions to step through.
    items.first.locator("button[title=Edit]").click()
    page.locator("textarea[aria-label=Summary]").fill("They took the pass.")
    page.locator(".summary-item button", has_text="Save").click()
    page.wait_for_function("document.querySelector('.summary-item .summary-text')?.textContent.includes('They took the pass.')", timeout=5000)
    f.check(w, "Edited" in items.first.inner_text(), "an edit is the summary now, marked as edited")
    f.check(w, items.first.locator("button[title='Version before']").count() == 0, "edits aren't versions to step through")

    # A message's menu: on screen at the top and bottom of the chat, nothing
    # to summarize there, deleting last.
    details(False)
    vw, vh = page.viewport_size["width"], page.viewport_size["height"]
    for which in ("first", "last"):
        msg = getattr(page.locator("article.msg"), which)
        msg.scroll_into_view_if_needed()
        msg.hover()
        msg.locator("button[title='More for this message']").click()
        menu = page.locator(".action-menu")
        menu.wait_for()
        page.wait_for_timeout(100)
        box = menu.bounding_box()
        f.check(w, box and box["x"] >= 0 and box["y"] >= 0 and box["x"] + box["width"] <= vw and box["y"] + box["height"] <= vh,
                f"the {which} message's menu fits on screen ({box}, {vw}x{vh})")
        labels = menu.locator("button[role=menuitem]").all_inner_texts()
        f.check(w, not any("Summarize" in l for l in labels), f"messages have no summarize item ({labels})")
        f.check(w, labels and "Delete" in labels[-1], f"deleting is last ({labels})")
        page.keyboard.press("Escape")
        menu.wait_for(state="detached")

    # Editing a summarized message puts its summary out of date (it's in
    # the prompt): the warning is back, and fixing rewrites just it.
    details(True)
    at = int(re.match(r"#(\d+)", items.first.locator("strong").inner_text()).group(1))
    details(False)
    first = page.locator("article.msg").nth(at)
    first.scroll_into_view_if_needed()
    first.hover()
    first.locator("button[title=Edit]").click()
    page.locator("textarea.edit").fill(f"Line {at}, said again.")
    page.locator("article.msg button", has_text="Save").click()
    f.check(w, appears(warn), "an out-of-date summary in the prompt brings the warning back")
    details(True)
    stale = page.locator(".summary-item .tag", has_text="out of date")
    stale.wait_for(timeout=5000)
    f.check(w, stale.count() == 1, "editing a summarized message puts its summary out of date")
    f.check(w, page.locator(".summaries .warn-text", has_text="out of date").count() == 1, "Details says so too")
    # A preset that doesn't summarize automatically leaves messages out on
    # purpose: no warnings then.
    p = api.get(f"/api/presets/{preset['id']}").json()
    api.put(f"/api/presets/{preset['id']}", data={**p, "summaries": {**p["summaries"], "auto": False}})
    page.locator(".summaries", has_text="doesn't summarize automatically").wait_for(timeout=5000)
    f.check(w, warn.count() == 0 and page.locator(".summaries .warn-text").count() == 0,
            "no warnings when the preset doesn't summarize automatically")
    api.put(f"/api/presets/{preset['id']}", data=p)
    f.check(w, appears(warn), "they're back with automatic summaries")
    count = items.count()
    fix = page.locator(".summaries button", has_text="Fix summaries")
    fix.click()
    f.check(w, "about 1 request" in answer(page), "rewriting it is one request")
    page.wait_for_function("!document.querySelector('.summary-item .tag')", timeout=10000)
    f.check(w, items.count() == count, "fixing rewrites it, and nothing else")

    # With little room for summaries, the oldest are summarized into one,
    # which can go back to the ones it was made from.
    p = api.get(f"/api/presets/{preset['id']}").json()
    api.put(f"/api/presets/{preset['id']}", data={**p, "summaries": {**p["summaries"], "max_total": 61}})
    page.wait_for_function(f"!({FIX}).disabled", timeout=5000)
    fix.click()
    answer(page)
    condensed = page.locator(".summary-item", has=page.locator(".summary-parts"))
    condensed.wait_for(timeout=15000)
    page.wait_for_function(f"({FIX}).disabled && !document.querySelector('.summary-status')", timeout=10000)
    condensed.locator("summary").first.click()
    parts = int(re.search(r"\d+", condensed.locator(".summary-parts > span").inner_text()).group())
    inner = condensed.locator(".summary-parts details")
    f.check(w, inner.count() == parts and inner.evaluate_all("l => l.every(d => !d.open)")
            and re.search(r"tokens", inner.first.locator("summary").inner_text()) is not None,
            f"each summary it's made from is folded, its size in its title ({inner.count()} of {parts})")
    before = items.count()
    f.check(w, parts >= 2, f"the oldest summaries are summarized into one ({parts})")
    s.shot("summaries-condensed", whole=False)
    condensed.locator("button[aria-label='Go back to the summaries it was made from']").click()
    answer(page)
    page.wait_for_function(f"document.querySelectorAll('.summary-item').length === {before - 1 + parts}", timeout=5000)
    f.check(w, condensed.count() == 0, "going back shows the summaries it was made from again")
    details(False)

    # A preset without the block says so, and adds it.
    api.put(f"/api/presets/{preset['id']}", data={**api.get(f"/api/presets/{preset['id']}").json(),
            "blocks": [b for b in api.get(f"/api/presets/{preset['id']}").json()["blocks"] if b["kind"] != "summary"]})
    s.goto(f"/presets/{preset['id']}")
    add = page.locator("button", has_text="Add the block")
    add.wait_for(timeout=10000)
    add.click()
    page.wait_for_selector("text=Add the block", state="detached", timeout=5000)
    f.check(w, page.locator(".block", has_text="Summaries").count() >= 1, "“Add the block” adds the Summaries block")
    # Sizes that don't fit say what's wrong as they're typed.
    longest = page.locator(".field", has_text="Summary max length").locator("input")
    f.check(w, "% of the context" in page.locator(".field", has_text="Summary max length").inner_text(), "sizes say what share of the context they are")
    longest.fill("400")
    longest.press("Tab")
    problem = page.locator(".summary-problem")
    f.check(w, appears(problem) and "at most half of Tokens summarized at once" in problem.inner_text(), "a summary longer than what it covers is refused")
    problem.scroll_into_view_if_needed()
    s.shot("summaries-preset", whole=False)
    longest.fill("60")
    longest.press("Tab")
    problem.wait_for(state="detached", timeout=5000)

    # Settings: which connection writes them.
    s.goto("/settings")
    pick = page.locator("button[aria-label='Summaries with']")
    pick.wait_for()
    f.check(w, "Same as replies" in pick.inner_text(), "summaries are written with the replies' connection by default")
    model = page.locator(".field", has_text="Summary model").locator(".combobox")
    f.check(w, "Its own" in model.locator("input").get_attribute("placeholder"), "left empty, the connection's own model")
    model.locator(".combobox-toggle").click()
    page.locator(".combobox-list li[role=option]", has_text="other-model").first.click()
    f.check(w, model.locator("input").input_value() == "other-model", "the summary model is picked from the provider's list")
    def saved(want):
        for _ in range(50):
            if api.get("/api/settings").json().get("summary_model") == want:
                return True
            page.wait_for_timeout(100)
        return False
    f.check(w, saved("other-model"), "and saved")
    model.locator("input").fill("")
    f.check(w, saved(None), "emptied, it's the connection's own again")
    s.no_errors("summaries")

def set_sound(s, when):
    """Set the sound when replies are done, through the API."""
    api = s.context.request
    settings = api.get("/api/settings").json()
    settings["reply_sound"] = {"when": when, "volume": 60}
    api.put("/api/settings", data=settings)


def check_sound(s, ids):
    print(f"- {s.name} sound when replies are done")
    page, f, w = s.page, s.failures, s.where("sound")
    # Count the notes played: each starts three oscillators.
    page.add_init_script("""(() => {
        window.__notes = 0;
        const make = AudioContext.prototype.createOscillator;
        AudioContext.prototype.createOscillator = function () { window.__notes += 1; return make.call(this); };
    })()""")
    notes = lambda: page.evaluate("window.__notes")
    s.goto("/settings")
    choice = page.locator(".segmented[aria-label=Sound]")
    pressed = lambda: choice.locator("button[aria-pressed=true]").inner_text()
    f.check(w, pressed() == "Off", f"it's off to begin with ({pressed()})")
    page.locator("button", has_text="Preview failure").click()
    f.check(w, notes() == 6, f"Preview plays it, off or not ({notes()})")
    choice.locator("button", has_text="Always").click()
    wait_saved(page)
    saved = s.context.request.get("/api/settings").json()["reply_sound"]
    f.check(w, saved == {"when": "always", "volume": 60}, f"it's saved in the settings ({saved})")
    # The volume's number keeps its width.
    widths = []
    for v in ("5", "100"):
        page.locator("input[aria-label=Volume]").fill(v)
        widths.append(page.locator(".sound-percent").bounding_box()["width"])
    f.check(w, widths[0] == widths[1], f"the volume's number keeps its width ({widths})")
    wait_saved(page)
    set_sound(s, "always")

    chat = s.context.request.post("/api/chats", data={"characters": [ids["aki"]]}).json()["id"]
    s.goto(f"/chat/{chat}")
    page.wait_for_selector("article.msg")
    played = lambda n, timeout=5000: page.wait_for_function(f"window.__notes === {n}", timeout=timeout) is not None
    send(page, "Hello")
    f.check(w, played(6), f"'Always' plays it in the chat in front ({notes()})")

    set_sound(s, "away")
    page.wait_for_timeout(500)  # the tab hears of the change
    send(page, "Hello again")
    page.wait_for_timeout(800)
    f.check(w, notes() == 6, f"'When away' doesn't, there ({notes()})")
    # Another window in front.
    page.evaluate("document.hasFocus = () => false")
    send(page, "Still there?")
    f.check(w, played(12), f"but does when this window isn't focused ({notes()})")
    page.evaluate("delete document.hasFocus")

    # Away from the chat, in the same tab, during a long reply: it isn't
    # watched there, but still heard of.
    page.locator(".composer textarea").fill("Which road?")
    page.locator(".composer button[type=submit]").click()
    page.locator(".msg.streaming .text").wait_for(timeout=5000)
    page.evaluate("""() => { window.__same = true; const a = document.createElement('a'); a.href = '/characters';
        document.body.append(a); a.click(); a.remove(); }""")
    page.wait_for_url("**/characters", timeout=5000)
    f.check(w, page.evaluate("window.__same === true"), "(it went there without reloading)")
    f.check(w, played(18, 30_000), f"and on another page ({notes()})")

    # Stopped: you were there.
    s.goto(f"/chat/{chat}")
    page.wait_for_selector("article.msg")
    page.evaluate("document.hasFocus = () => false")
    before = notes()
    page.locator(".composer textarea").fill("Which road?")
    page.locator(".composer button[type=submit]").click()
    page.locator(".msg.streaming .text").wait_for(timeout=5000)
    page.locator(".composer button.danger").click()
    page.wait_for_selector(".composer button[type=submit]", timeout=10000)
    page.wait_for_timeout(800)
    f.check(w, notes() == before, f"nothing plays when it's stopped ({notes() - before})")
    set_sound(s, "off")


def check_avatars(s, ids):
    print(f"- {s.name} pictures: shown bigger, changed, and a chat's own")
    page, f, w = s.page, s.failures, s.where("avatars")
    api = s.context.request
    viewer = page.locator(".picture-viewer")

    def shows_bigger(button, what):
        button.click()
        f.check(w, appears(viewer) and viewer.locator(".viewer-step").count() == 0,
                f"{what}: clicking the picture shows it bigger, alone")
        page.keyboard.press("Escape")
        f.check(w, viewer.count() == 0, f"{what}: and Escape closes it")

    s.goto(f"/characters/{ids['aki']}")
    f.check(w, page.locator(".character-head input[type=file]").count() == 0, "the page's picture doesn't change it")
    shows_bigger(page.locator(".character-head .avatar-button"), "character page")
    # In the Card tab, with the card: Revert takes it back too.
    s.goto(f"/characters/{ids['aki']}?tab=card")
    before = api.get(f"/api/characters/{ids['aki']}").json()["avatar_id"]
    change = page.locator(".card label.button", has_text="Change avatar").locator("input[type=file]")
    f.check(w, change.count() == 1, "the card's panel has Change avatar")
    change.set_input_files({"name": "blue.png", "mimeType": "image/png", "buffer": png(40, 60, (30, 30, 220))})
    page.wait_for_function(f"fetch('/api/characters/{ids['aki']}').then(r => r.json()).then(d => d.avatar_id !== '{before}')",
                           timeout=5000)
    wait_saved(page)
    revert = page.locator("button", has_text="Revert changes")
    f.check(w, revert.is_enabled(), "a new avatar is a change to revert")
    revert.click()
    page.wait_for_function(f"fetch('/api/characters/{ids['aki']}').then(r => r.json()).then(d => d.avatar_id === '{before}')",
                           timeout=8000)
    wait_saved(page)
    f.check(w, api.get(f"/api/characters/{ids['aki']}").json()["avatar_id"] == before, "Revert puts the avatar back")

    chat = api.post("/api/chats", data={"characters": [ids["aki"]]}).json()["id"]
    s.goto(f"/chat/{chat}")
    page.wait_for_selector("article.msg")
    shows_bigger(page.locator("article.msg .msg-side .avatar-button").first, "chat")

    # An avatar for this chat only, from the character's menu in the cast.
    s.goto(f"/chat/{chat}/details")
    member = page.locator(".cast-member").first

    def from_menu(item):
        member.locator("button[aria-haspopup=menu]").click()
        return page.locator(".action-menu [role=menuitem]", has_text=item)

    f.check(w, from_menu("Use its own avatar again").count() == 0, "nothing to clear before there's one")
    page.keyboard.press("Escape")
    with page.expect_file_chooser() as chooser:
        from_menu("Change avatar for this chat").click()
    chooser.value.set_files({"name": "red.png", "mimeType": "image/png", "buffer": png(40, 60, (220, 30, 30))})
    srcs = lambda sel: page.evaluate(f"[...document.querySelectorAll({sel!r})].map(i => i.getAttribute('src'))")
    own = lambda sel: all("/files/" in (x or "") for x in srcs(sel)) and srcs(sel)
    page.wait_for_function("[...document.querySelectorAll('.cast-member img.avatar')].some(i => i.src.includes('/files/'))", timeout=5000)
    f.check(w, own("article.msg .msg-side img.avatar"), f"the chat's messages show it ({srcs('article.msg .msg-side img.avatar')})")
    f.check(w, own(".chat-head img.avatar"), "and its head")
    f.check(w, own(".cast-member img.avatar"), "and its details")
    listed = next(c for c in api.get("/api/chats").json() if c["id"] == chat)["cast"][0]
    f.check(w, listed.get("picture"), f"and the chat list ({listed})")
    others = api.get("/api/chats").json()
    f.check(w, not any(c["cast"][0].get("picture") for c in others if c["id"] != chat), "other chats keep its own")
    s.shot("chat-own-avatar")
    from_menu("Use its own avatar again").click()
    page.wait_for_function("[...document.querySelectorAll('article.msg .msg-side img.avatar')].every(i => i.src.includes('/avatar?v='))",
                           timeout=5000)
    f.check(w, from_menu("Use its own avatar again").count() == 0, "and the menu puts its own back")
    page.keyboard.press("Escape")

    # Shown small, a big avatar comes shrunk to about that size already; the
    # bigger view has it whole.
    changed = api.put(f"/api/characters/{ids['aki']}/avatar", data=png(900, 1350, (90, 160, 60)), headers={"content-type": "image/png"})
    f.check(w, changed.ok, "a big avatar is taken")
    s.goto(f"/chat/{chat}")
    for where in ["article.msg .msg-side img.avatar", ".chat-head img.avatar"]:
        page.wait_for_function("sel => { const i = document.querySelector(sel); return i && i.complete && /[?&]w=/.test(i.currentSrc); }",
                               arg=where, timeout=5000)
        got = page.evaluate("""async sel => {
            const i = document.querySelector(sel), r = await fetch(i.currentSrc);
            const b = await createImageBitmap(await r.blob());
            return { type: r.headers.get("content-type"), width: b.width, shown: i.clientWidth * devicePixelRatio };
        }""", where)
        f.check(w, got["type"] == "image/webp" and 0.88 <= got["width"] / got["shown"] <= 1.25, f"{where}: it comes in the size shown ({got})")
    page.locator("article.msg .msg-side .avatar-button").first.click()
    appears(viewer)
    page.wait_for_function("document.querySelector('.picture-viewer img')?.naturalWidth === 900", timeout=5000)
    f.check(w, True, "and clicked, it's shown whole")
    page.keyboard.press("Escape")


CHECKS = [
    check_markdown, check_message_html, check_chat_scroll, check_stream_steady, check_send, check_typing_at_bottom, check_message_editor, check_chat_actions, check_preset_editor,
    check_lorebook, check_model_picker, check_keyring, check_personas, check_lore_panel,
    check_character_page, check_importers, check_library, check_autosave, check_reply_with, check_side_panel, check_character_browsing, check_scroll_kept,
    check_character_editor, check_stop_sequences, check_model_cache, check_chat_layout, check_sidebar,
    check_recent, check_regexes, check_stop, check_chat_info, check_group_chat,
    check_themes, check_authors_note, check_swipe_keys, check_touch_swipe, check_clock_skew, check_logs, check_theme_gallery, check_layout_gallery, check_layouts, check_message_settings, check_reasoning,
    check_summaries, check_st_import, check_lists, check_sound, check_avatars,
]

SIZES = {"desktop": DESKTOP, "phone": PHONE}
TIMES = ROOT / "target" / "browser-check-times.json"


class Placeholder(dict):
    """Ids for listing the page labels before anything is seeded."""
    def __missing__(self, key):
        return "x"


def all_items(only):
    names = [label for label, _, _ in pages(Placeholder())] + [c.__name__ for c in CHECKS]
    if only:
        names = [n for n in names if any(o in n for o in only.split(","))]
    return [(size, n) for size in SIZES for n in names]


def run_items(browser, size, items, out, failures, ids, times):
    s = Session(browser, size, SIZES[size], out, failures)
    by_label = {label: (path, prep) for label, path, prep in pages(ids)}
    by_name = {c.__name__: c for c in CHECKS}
    for name in items:
        began = time.monotonic()
        if name in by_label:
            path, prep = by_label[name]
            try:
                # The page's own header: on a phone, a character opened from the
                # list replaces the list's.
                s.page_pass(name, path, ready=".character-hub .page-head" if name == "characters-open" else ".page-head, .chat-head", before_shot=prep)
            except Exception as e:
                failures.add(s.where(name), f"{name}: crashed: {e}")
        else:
            try:
                by_name[name](s, ids)
            except Exception as e:
                failures.add(s.where(name), f"{name} crashed: {e}\n{traceback.format_exc(limit=3)}")
                try:
                    s.shot(f"crash-{name}", whole=False)
                except Exception:
                    pass
        times[f"{size}:{name}"] = round(time.monotonic() - began, 1)
    s.context.close()


def worker(spec):
    """Run one share of the items; results go to a JSON file."""
    global PORT, MOCK_PORT, BASE
    PORT, MOCK_PORT = spec["port"], spec["mock_port"]
    BASE = f"http://127.0.0.1:{PORT}"
    out = Path(spec["out"])
    failures, times = Failures(), {}
    mock = subprocess.Popen([sys.executable, str(Path(__file__).with_name("mock_provider.py")), str(MOCK_PORT), "0.05"])
    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(headless=not spec["headed"])
            with fresh_server(Path(spec["exe"]), out / f"server-{spec['size']}-{spec['n']}.log") as ids:
                run_items(browser, spec["size"], spec["items"], out, failures, ids, times)
            browser.close()
    except Exception as e:
        failures.add(f"[{spec['size']}] worker {spec['n']}", f"worker crashed: {e}\n{traceback.format_exc(limit=3)}")
    finally:
        mock.terminate()
        mock.wait()
    Path(spec["result"]).write_text(json.dumps({"failures": failures.items, "times": times}))


def share(items, jobs, times):
    """Split each size's items between `jobs` workers, longest first, by
    how long they took last time."""
    shares = []
    for size in SIZES:
        mine = sorted((n for sz, n in items if sz == size), key=lambda n: -times.get(f"{size}:{n}", 20))
        bins = [[0.0, []] for _ in range(min(jobs, len(mine)))]
        for n in mine:
            b = min(bins, key=lambda b: b[0])
            b[0] += times.get(f"{size}:{n}", 20)
            b[1].append(n)
        shares += [(size, b[1]) for b in bins]
    return shares


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--no-build", action="store_true")
    ap.add_argument("--out", default=str(ROOT / "target" / "browser-check"))
    ap.add_argument("--only", help="run only pages and checks whose name contains this (or one of these, comma-separated)")
    ap.add_argument("--size", choices=list(SIZES), help="only this size (default: all)")
    ap.add_argument("-j", "--jobs", type=int, default=max(1, min(8, (os.cpu_count() or 2) // 3)),
                    help="workers per size, side by side (default: a third of the CPUs, at most 8)")
    ap.add_argument("--headed", action="store_true")
    ap.add_argument("--worker", help=argparse.SUPPRESS)
    args = ap.parse_args()
    if args.worker:
        worker(json.loads(args.worker))
        return
    out = Path(args.out)
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True, exist_ok=True)

    # CARGO_TARGET_DIR lets it build beside a shima that's running (and
    # locking its binary) from the usual folder.
    target = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "target")
    if not target.is_absolute():
        target = ROOT / target
    exe = target / "debug" / ("shima.exe" if os.name == "nt" else "shima")
    # Trunk runs from the UI's folder: a relative CARGO_TARGET_DIR would put
    # a second build there.
    os.environ["CARGO_TARGET_DIR"] = str(target)
    began = time.monotonic()
    if not args.no_build:
        subprocess.run(["trunk", "build"], cwd=ROOT / "crates" / "shima-ui", check=True)
        subprocess.run(["cargo", "build", "-p", "shima-server"], cwd=ROOT, check=True)
    built = time.monotonic()

    items = [(sz, n) for sz, n in all_items(args.only) if not args.size or sz == args.size]
    if not items:
        sys.exit(f"nothing matches --only {args.only}")
    try:
        times = json.loads(TIMES.read_text())
    except (OSError, ValueError):
        times = {}
    shares = share(items, args.jobs, times)
    procs = []
    for n, (size, names) in enumerate(shares):
        spec = {"n": n, "size": size, "items": names, "port": PORT + 2 * n, "mock_port": MOCK_PORT + 2 * n,
                "out": str(out), "exe": str(exe), "headed": args.headed, "result": str(out / f"worker-{n}.json")}
        log = open(out / f"worker-{n}.log", "w", encoding="utf-8")
        procs.append((spec, log, subprocess.Popen([sys.executable, __file__, "--worker", json.dumps(spec)],
                                                  stdout=log, stderr=subprocess.STDOUT, env={**os.environ, "PYTHONUTF8": "1"})))
    print(f"{len(items)} pages and checks, {len(procs)} workers (logs in {out})")
    failures = []
    for spec, log, proc in procs:
        proc.wait()
        log.close()
        try:
            result = json.loads(Path(spec["result"]).read_text())
        except (OSError, ValueError):
            result = {"failures": [f"[{spec['size']}] worker {spec['n']}: it stopped without results; see worker-{spec['n']}.log"], "times": {}}
        failures += result["failures"]
        times.update(result["times"])
    TIMES.write_text(json.dumps(times, indent=1, sort_keys=True))

    slowest = sorted(((t, k) for k, t in times.items() if k.split(":", 1)[1] in {n for _, n in items}), reverse=True)[:5]
    print(f"build {built - began:.0f}s, checks {time.monotonic() - built:.0f}s; slowest: "
          + ", ".join(f"{k} {t:.0f}s" for t, k in slowest))
    print(f"Screenshots: {out}")
    if failures:
        print(f"{len(failures)} failed:")
        for item in failures:
            print("  " + item.replace("\n", "\n    "))
        sys.exit(1)
    print("all good")


if __name__ == "__main__":
    main()
