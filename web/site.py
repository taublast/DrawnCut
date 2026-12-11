"""Writes the site's pages in every language into dist: English at the root, the others under
/de/, /es/... Texts come from site-i18n.json (English text -> translation). Run by web.ps1."""
import json, os, sys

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

def page(name, lang):
    s = open(os.path.join(here, name), encoding="utf-8").read()
    if lang != "en":
        for en, tr in texts.items():
            s = s.replace(en, tr[lang])
    pre = "" if lang == "en" else lang + "/"
    s = s.replace('<html lang="en">', f'<html lang="{"sr-Latn" if lang == "sr" else lang}">')
    s = s.replace('href="./"', f'href="/{pre}"').replace('href="./#desktop"', f'href="/{pre}#desktop"')
    s = s.replace('href="download.html"', f'href="/{pre}download.html"')
    path = "" if name == "index.html" else name
    alt = "".join(f'<link rel="alternate" hreflang="{"sr-Latn" if c == "sr" else c}" href="{SITE}/{"" if c == "en" else c + "/"}{path}" />\n'
                  for c, _ in LANGS) + f'<link rel="alternate" hreflang="x-default" href="{SITE}/{path}" />\n'
    # A first visit from a browser in one of the other languages goes to that language; a choice
    # made in the menu is kept and always wins.
    go = ('<script>(function(){try{if(localStorage.getItem("dc-lang"))return}catch(e){return}'
          'var l=((navigator.languages&&navigator.languages[0])||navigator.language||"").toLowerCase()'
          f'.match(/^({codes})\\b/);if(l)location.replace("/"+l[1]+location.pathname+location.search+location.hash)}})();</script>\n'
          if lang == "en" else "")
    s = s.replace("<head>\n", f'<head>\n<base href="/" />\n{go}<link rel="canonical" href="{SITE}/{pre}{path}" />\n{alt}', 1)
    items = "".join(f'<span lang="{c}" aria-current="true">{flag(c)}{n}</span>' if c == lang else
                    f'<a href="/{"" if c == "en" else c + "/"}{path}" hreflang="{c}" lang="{c}" '
                    f'onclick="try{{localStorage.setItem(\'dc-lang\',\'{c}\')}}catch(e){{}}">{flag(c)}{n}</a>' for c, n in LANGS)
    menu = (f'<details class="lang-menu"><summary title="Language">{flag(lang)}{dict(LANGS)[lang]}</summary>'
            f'<div class="lang-list">{items}</div></details>')
    s = s.replace('<a class="hire-btn"', menu + '<a class="hire-btn"', 1)
    out = os.path.join(dist, pre.rstrip("/"), name) if pre else os.path.join(dist, name)
    os.makedirs(os.path.dirname(out), exist_ok=True)
    open(out, "w", encoding="utf-8", newline="\n").write(s)
    return s

for name in ["index.html", "download.html"]:
    for lang, _ in LANGS:
        page(name, lang)
# Every text must have been used somewhere, or a page changed under its translation.
both = open(os.path.join(here, "index.html"), encoding="utf-8").read() + open(os.path.join(here, "download.html"), encoding="utf-8").read()
missing = [en for en in texts if en not in both]
if missing:
    sys.exit("site-i18n.json texts no longer on the pages: " + "; ".join(missing))
