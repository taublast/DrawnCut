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
    items = "".join(f'<span lang="{c}" aria-current="true">{n}</span>' if c == lang else
                    f'<a href="/{"" if c == "en" else c + "/"}{path}" hreflang="{c}" lang="{c}" '
                    f'onclick="try{{localStorage.setItem(\'dc-lang\',\'{c}\')}}catch(e){{}}">{n}</a>' for c, n in LANGS)
    menu = (f'<details class="lang-menu"><summary title="Language">{dict(LANGS)[lang]}</summary>'
            f'<div class="lang-list">{items}</div></details>')
    s = s.replace("</nav>", menu + "</nav>", 1)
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
