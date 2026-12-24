#!/usr/bin/env python3
"""All of dubplate's guides (docs/*.html) as one page that opens without the internet:
dubplate-guide.html, shipped in the Windows and Mac downloads and on its own in each release.

    python3 tools/make-guide.py [DOCS [OUT]]     defaults: docs, dubplate-guide.html

The pages go in the order of the guides' sidebar. Each becomes a section (id = its file name
without .html), its ids get the page's name in front (install.html#mac becomes #install--mac) and
links between pages are turned into links within the page. The stylesheet and its fonts
(docs/fonts, ~220 KB as text) are put inside the page, so it looks the same with no connection.
"""
import base64
import html
import pathlib
import re
import sys

docs = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else "docs")
out = pathlib.Path(sys.argv[2] if len(sys.argv) > 2 else "dubplate-guide.html")

index = (docs / "index.html").read_text(encoding="utf-8")
side = re.search(r'<aside class="side">(.*?)</aside>', index, re.S).group(1)
order = []
for href in re.findall(r'<summary><a href="([^"#]+\.html)"', side):
    if href not in order:
        order.append(href)
assert order and order[0] == "index.html", order
cargo = (docs.parent / "Cargo.toml").read_text(encoding="utf-8")
version = re.search(r'^version = "(.*)"', cargo, re.M).group(1)


def stem(name):
    return name[: -len(".html")]


def fix_links(text, page):
    """page.html#x -> #page--x, page.html -> #page, #x -> #<page>--x; ids likewise"""

    def href(m):
        url = m.group(1)
        if re.match(r"[a-z]+:|//", url):
            return m.group(0)  # the web, mail
        name, _, frag = url.partition("#")
        if name and not name.endswith(".html"):
            return m.group(0)
        target = stem(name) if name else page
        if name and stem(name) not in pages:
            return m.group(0)
        return 'href="#%s"' % (f"{target}--{frag}" if frag else target)

    text = re.sub(r'href="([^"]*)"', href, text)
    text = re.sub(r'\bid="([^"]+)"', lambda m: f'id="{page}--{m.group(1)}"', text)
    return text


pages = {stem(n) for n in order}
sections = []
for name in order:
    s = (docs / name).read_text(encoding="utf-8")
    main = re.search(r"<main>(.*?)</main>", s, re.S).group(1)
    main = re.sub(r'<nav class="next".*?</nav>', "", main, flags=re.S)
    sections.append(f'<section class="page" id="{stem(name)}">\n{fix_links(main.strip(), stem(name))}\n</section>')

# the sidebar: every page's sections, all closed, links within this page
side = fix_links(side, "index").replace(' aria-current="page"', "")
side = side.replace("<details open>", "<details>").replace('<details id="index--nav" open>', '<details id="nav" open>')
side = side.replace(
    "</nav>\n</details>",
    "</nav>\n</details>\n"
    f'<p class="offline">dubplate {html.escape(version)} · this page holds all the guides and works without the internet. '
    'Online: <a href="https://vesper-null.github.io/dubplate/">vesper-null.github.io/dubplate</a></p>',
    1,
)
assert 'class="offline"' in side

head = index[: index.index("</head>")]
head = re.sub(r"<title>.*?</title>", f"<title>dubplate {html.escape(version)}: the guides</title>", head, flags=re.S)
css = (docs / "guide.css").read_text(encoding="utf-8")


def font(m):
    data = (docs / "fonts" / m.group(1)).read_bytes()
    return 'url("data:font/woff2;base64,%s")' % base64.b64encode(data).decode()


css, fonts = re.subn(r"url\(fonts/([\w.-]+\.woff2)\)", font, css)
assert fonts and "url(fonts/" not in css, "guide.css: fonts not found"
head = head.replace('<link rel="stylesheet" href="guide.css">', "<style>\n" + css + """
.page + .page { margin-top: 4.5rem; padding-top: 2.5rem; border-top: 1px solid color-mix(in srgb, currentColor 18%, transparent); }
.offline { font-size: 12.5px; line-height: 1.45; color: var(--mute); margin-top: 18px; padding-top: 14px; border-top: 1px solid var(--line); }
</style>""")
assert "<style>" in head, "the stylesheet link wasn't found"

script = """<script>
if (window.matchMedia("(max-width: 860px)").matches) document.getElementById("nav").removeAttribute("open");
// mark the page and section being read in the sidebar, and open that page's list
(function () {
  var links = {};
  document.querySelectorAll(".side nav a").forEach(function (a) { links[a.hash.slice(1)] = a; });
  var heads = Array.prototype.filter.call(document.querySelectorAll("main section.page, main h2[id]"), function (h) { return links[h.id]; });
  if (!heads.length) return;
  var last;
  function mark() {
    var cur = heads[0];
    heads.forEach(function (h) { if (h.getBoundingClientRect().top < 140) cur = h; });
    if (cur === last) return;
    last = cur;
    Object.keys(links).forEach(function (k) { links[k].classList.toggle("on", k === cur.id); });
    var d = links[cur.id].closest(".toc > li > details");
    if (d) d.open = true;
  }
  document.addEventListener("scroll", mark, { passive: true });
  mark();
})();
</script>"""

page = f"""{head}</head>
<body>
<div class="shell">
<aside class="side">{side}</aside>
<main>
{chr(10).join(sections)}
</main>
</div>
{script}
</body>
</html>
"""
# every link within the page must land somewhere
ids = set(re.findall(r'\bid="([^"]+)"', page))
broken = sorted({h for h in re.findall(r'href="#([^"]+)"', page) if h not in ids})
if broken:
    sys.exit("links to nowhere: " + ", ".join(broken))
out.write_text(page, encoding="utf-8")
print(f"{out}: {len(order)} guides, {len(page) // 1024} KB")
