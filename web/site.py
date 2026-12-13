"""Writes the site's pages in every language into dist: English at the root, the others under
/de/, /es/... Texts come from site-i18n.json (English text -> translation). Run by web.ps1."""
import json, os, re, sys, datetime, hashlib

SITE = "https://drawncut.com"
# English first, then by their own names, Latin script before Cyrillic (as in the app).
LANGS = [("en", "English"), ("de", "Deutsch"), ("es", "Español"), ("fr", "Français"), ("it", "Italiano"),
         ("pt", "Português"), ("sr", "Srpski"), ("ru", "Русский")]
here = os.path.dirname(os.path.abspath(__file__))
dist = sys.argv[1]
texts = json.load(open(os.path.join(here, "site-i18n.json"), encoding="utf-8"))
codes = "|".join(c for c, _ in LANGS[1:])

# Small flags left of the language names (3:2, simple shapes, no coats of arms).
def _bands(colors, vertical=False):
    n = len(colors)
    if vertical:
        return "".join(f'<rect x="{i*30/n:g}" width="{30/n:g}" height="20" fill="{c}"/>' for i, c in enumerate(colors))
    return "".join(f'<rect y="{i*20/n:g}" width="30" height="{20/n:g}" fill="{c}"/>' for i, c in enumerate(colors))
FLAGS = {
    "en": '<rect width="30" height="20" fill="#012169"/><path d="M0 0L30 20M30 0L0 20" stroke="#fff" stroke-width="4"/>'
          '<path d="M0 0L30 20M30 0L0 20" stroke="#C8102E" stroke-width="1.6"/><path d="M15 0V20M0 10H30" stroke="#fff" stroke-width="6"/>'
          '<path d="M15 0V20M0 10H30" stroke="#C8102E" stroke-width="3.4"/>',
    "de": _bands(["#000", "#DD0000", "#FFCE00"]),
    "es": '<rect width="30" height="20" fill="#AA151B"/><rect y="5" width="30" height="10" fill="#F1BF00"/>',
    "fr": _bands(["#0055A4", "#fff", "#EF4135"], True),
    "it": _bands(["#009246", "#fff", "#CE2B37"], True),
    "pt": '<rect width="30" height="20" fill="#FF0000"/><rect width="12" height="20" fill="#006600"/><circle cx="12" cy="10" r="4.2" fill="#FFCC00"/>',
    "sr": _bands(["#C6363C", "#0C4076", "#fff"]),
    "ru": _bands(["#fff", "#0039A6", "#D52B1E"]),
}
def flag(c):
    return f'<svg class="flag" viewBox="0 0 30 20" width="21" height="14" aria-hidden="true">{FLAGS[c]}</svg>'

OG_LOCALE = {"en": "en_US", "de": "de_DE", "es": "es_ES", "fr": "fr_FR", "it": "it_IT", "pt": "pt_PT", "sr": "sr_RS", "ru": "ru_RU"}

def social(s, lang, url):
    """Link previews (Open Graph, X) and the app's structured data, from the page's own title and description."""
    # A page can give its link previews a shorter title than its <title>: <!--og:title ...-->.
    title = (re.search(r"<!--og:title (.*?)-->", s) or re.search(r"<title>(.*?)</title>", s)).group(1)
    desc = re.search(r'<meta name="description" content="(.*?)"', s).group(1)
    data = json.dumps({"@context": "https://schema.org", "@type": "SoftwareApplication", "name": "DrawnCut",
                       "url": SITE + "/", "description": desc, "inLanguage": "sr-Latn" if lang == "sr" else lang,
                       "applicationCategory": "MultimediaApplication", "operatingSystem": "macOS, Windows, Web",
                       "image": SITE + "/og.png", "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"}},
                      ensure_ascii=False)
    return (f'<meta property="og:type" content="website" />\n<meta property="og:site_name" content="DrawnCut" />\n'
            f'<meta property="og:title" content="{title}" />\n<meta property="og:description" content="{desc}" />\n'
            f'<meta property="og:url" content="{url}" />\n<meta property="og:locale" content="{OG_LOCALE[lang]}" />\n'
            f'<meta property="og:image" content="{SITE}/og.png" />\n<meta property="og:image:width" content="1280" />\n'
            f'<meta property="og:image:height" content="640" />\n'
            '<meta property="og:image:alt" content="DrawnCut: record your screen, cut to the exact frame" />\n'
            f'<meta name="twitter:card" content="summary_large_image" />\n<meta name="twitter:image" content="{SITE}/og.png" />\n'
            f'<meta name="theme-color" content="#12141a" />\n<script type="application/ld+json">{data}</script>\n')

def stamp(file):
    """A short hash of a file as served: its address changes with its content, so no browser keeps an old copy."""
    return hashlib.sha256(open(os.path.join(dist, file), "rb").read()).hexdigest()[:10]

def stamp_code():
    """The cutter's code files reach the page under stamped addresses, each file naming the next stamped:
    the wasm in the emscripten glue, mediabunny in trim.js. Runs once before the pages are written."""
    for path, old, new in [("DrawnCut.js", '"DrawnCut.wasm"', "DrawnCut.wasm"), ("trim.js", '"./mediabunny.min.js"', "mediabunny.min.js")]:
        f = os.path.join(dist, path)
        if not os.path.exists(f):
            continue
        t = open(f, encoding="utf-8").read()
        t = re.sub(re.escape(old[:-1]) + r'(\?v=[0-9a-f]+)?"', old[:-1] + f'?v={stamp(new)}"', t)
        open(f, "w", encoding="utf-8", newline="\n").write(t)

def page(name, lang):
    s = open(os.path.join(here, name), encoding="utf-8").read()
    for f in ["site.css", "downloads.js", "DrawnCut.js", "drawnui_host.js", "./trim.js", "icon-web.svg", "icon-desktop.svg", "favicon.ico"]:
        if os.path.exists(os.path.join(dist, f)):
            s = s.replace(f'"{f}"', f'"{f}?v={stamp(f)}"')
    if lang != "en":
        for en, tr in texts.items():
            s = s.replace(en, tr[lang])
    pre = "" if lang == "en" else lang + "/"
    s = s.replace('<html lang="en">', f'<html lang="{"sr-Latn" if lang == "sr" else lang}">')
    s = s.replace('href="./"', f'href="/{pre}"').replace('href="./#desktop"', f'href="/{pre}#desktop"')
    s = s.replace('href="download.html"', f'href="/{pre}download"').replace('href="help.html"', f'href="/{pre}help"')
    path = "" if name == "index.html" else name.removesuffix(".html")
    alt = "".join(f'<link rel="alternate" hreflang="{"sr-Latn" if c == "sr" else c}" href="{SITE}/{"" if c == "en" else c + "/"}{path}" />\n'
                  for c, _ in LANGS) + f'<link rel="alternate" hreflang="x-default" href="{SITE}/{path}" />\n'
    # A first visit from a browser in one of the other languages goes to that language; a choice
    # made in the menu is kept and always wins.
    go = ('<script>(function(){try{if(localStorage.getItem("dc-lang"))return}catch(e){return}'
          'var l=((navigator.languages&&navigator.languages[0])||navigator.language||"").toLowerCase()'
          f'.match(/^({codes})\\b/);if(l)location.replace("/"+l[1]+location.pathname+location.search+location.hash)}})();</script>\n'
          if lang == "en" else "")
    s = s.replace("<head>\n", f'<head>\n<base href="/" />\n{go}<link rel="canonical" href="{SITE}/{pre}{path}" />\n{alt}{social(s, lang, f"{SITE}/{pre}{path}")}', 1)
    items = "".join(f'<span lang="{c}" aria-current="true">{flag(c)}{n}</span>' if c == lang else
                    f'<a href="/{"" if c == "en" else c + "/"}{path}" hreflang="{c}" lang="{c}" '
                    f'onclick="try{{localStorage.setItem(\'dc-lang\',\'{c}\')}}catch(e){{}}">{flag(c)}{n}</a>' for c, n in LANGS)
    menu = (f'<details class="lang-menu"><summary title="Language">{flag(lang)}{dict(LANGS)[lang]}</summary>'
            f'<div class="lang-list">{items}</div></details>')
    s = s.replace("</nav>", menu + "</nav>", 1)
    if name == "help.html":
        s = s.replace('src="settings-en.png"', f'src="settings-{lang}.png"')
        qa = re.findall(r"<h3>(.*?)</h3>\s*<p>(.*?)</p>", s)
        faq = json.dumps({"@context": "https://schema.org", "@type": "FAQPage", "mainEntity": [
            {"@type": "Question", "name": q, "acceptedAnswer": {"@type": "Answer", "text": a}} for q, a in qa]}, ensure_ascii=False)
        s = s.replace("</head>", f'<script type="application/ld+json">{faq}</script>\n</head>', 1)
    out = os.path.join(dist, pre.rstrip("/"), name) if pre else os.path.join(dist, name)
    os.makedirs(os.path.dirname(out), exist_ok=True)
    open(out, "w", encoding="utf-8", newline="\n").write(s)
    return s

stamp_code()

for name in ["index.html", "download.html", "help.html"]:
    for lang, _ in LANGS:
        page(name, lang)
# Sitemap with every language version of each page, robots.txt pointing to it.
today = datetime.date.today().isoformat()
def loc(c, path): return f"{SITE}/{'' if c == 'en' else c + '/'}{path}"
urls = "".join(f"<url><loc>{loc(c, path)}</loc><lastmod>{today}</lastmod>"
               + "".join(f'<xhtml:link rel="alternate" hreflang="{"sr-Latn" if a == "sr" else a}" href="{loc(a, path)}"/>' for a, _ in LANGS)
               + f'<xhtml:link rel="alternate" hreflang="x-default" href="{loc("en", path)}"/></url>\n'
               for path in ["", "download", "help"] for c, _ in LANGS)
open(os.path.join(dist, "sitemap.xml"), "w", encoding="utf-8", newline="\n").write(
    '<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" '
    'xmlns:xhtml="http://www.w3.org/1999/xhtml">\n' + urls + "</urlset>\n")
open(os.path.join(dist, "robots.txt"), "w", newline="\n").write(f"User-agent: *\nAllow: /\nSitemap: {SITE}/sitemap.xml\n")

# Every text must have been used somewhere, or a page changed under its translation.
both = "".join(open(os.path.join(here, n), encoding="utf-8").read() for n in ["index.html", "download.html", "help.html"])
missing = [en for en in texts if en not in both]
if missing:
    sys.exit("site-i18n.json texts no longer on the pages: " + "; ".join(missing))
