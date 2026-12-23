<!-- HIDDEN 1: a comment at the start -->
**1. Comments.** Nothing in this message should say HIDDEN. One in <!-- HIDDEN 2 --> a line.

<!--
HIDDEN 3: several lines

HIDDEN 4: with an *empty* line and a <b>tag</b>
-->

In code they stay: `<!-- shown -->`

**2. Text.** <b>bold</b>, <i>italic</i>, <u>underlined</u>, <s>struck</s>, <mark>marked</mark>, H<sub>2</sub>O, x<sup>2</sup>, <kbd>Ctrl</kbd>, <small>small</small>, <span style="color: tomato">tomato</span>, <font color="orange">orange</font>, <ruby>漢字<rt>kanji</rt></ruby>, <abbr title="Shown on hover">hover me</abbr>.

<center>**3. Centered and bold**</center>

<details><summary>**4. Click to open**</summary>
Markdown *works* in here, "with quotes".

- one
- two
</details>
*This line is italic.*

<style>
.card { border: 2px solid mediumpurple; border-radius: 10px; padding: 10px; animation: pulse 2s infinite alternate; }
.card .bar { height: 8px; width: 70%; background: mediumpurple; }
@keyframes pulse { from { border-color: mediumpurple; } to { border-color: tomato; } }
</style>
<div
  class="card"
  title="a tag over several lines">
    <!-- HIDDEN 5: inside a block -->
    <b>5. Card</b> with a pulsing border

    <div class="bar"></div>
</div>
**This line is bold**, and below the card.

<status>
6. HP: 10
MP: *5* (its own line, the number italic, no status tag)
</status>

<table>
<tr><th>7. Table</th><th>Value</th></tr>
<tr><td colspan="2" align="center">both columns</td></tr>
</table>

8. <progress value="7" max="10"></progress> <a href="https://example.com/?a=1&amp;b=2">a link</a> <img alt="a blue dot" width="16" src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkaPhfDwAEAQH/7yMK/gAAAABJRU5ErkJggg==">

9. Not run, shown as text: <script>document.title = "BROKEN"</script> <b onclick="document.title = 'BROKEN'">clicking this does nothing</b>

```html
<!-- 10. Code stays as written -->
<style>body { display: none }</style>
```
