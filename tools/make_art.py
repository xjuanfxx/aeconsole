"""Draws the images of the README: the animated banner, the feature cards, the themes and the setup.

    python tools/make_art.py <shots> <film>

<shots> has the console's own pictures, made with demo data by the plugin itself:
    rundll32 aeconsole.dll,AeConsoleRenderDemo <png> <theme> <view> <query>
<film> has the setup's frames, from a setup built with SETUP_PREVIEW=1:
    AeConsole-Setup.exe --render <film> film
Needs Pillow and Microsoft Edge (Windows).
"""
import glob
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "docs" / "img"
EDGE = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
SHOTS, FILM = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
MARK = (ROOT / "docs/brand/aeconsole-mark.svg").as_uri()

CSS = f"""
@font-face {{ font-family: Archivo; src: url({(ROOT / 'fonts/ArchivoExpanded-ExtraBold.ttf').as_uri()}); }}
@font-face {{ font-family: Inter; src: url({(ROOT / 'fonts/Inter-Regular.ttf').as_uri()}); }}
@font-face {{ font-family: Mono; src: url({(ROOT / 'fonts/JetBrainsMono-Medium.ttf').as_uri()}); }}
* {{ box-sizing: border-box; margin: 0; }}
body {{ background: transparent; font-family: Inter; color: #CDD6F4; }}
.ink {{ background: radial-gradient(60% 75% at 30% 30%, #7A80C255, transparent), radial-gradient(50% 60% at 85% 90%, #7A80C22e, transparent), #11111B; border-radius: 28px; overflow: hidden; position: relative; }}
.ui {{ display: block; border-radius: 18px; box-shadow: 0 0 0 1.5px #45475A, 0 30px 70px #000a; }}
i {{ font-style: normal; color: #7A80C2; }}
kbd {{ font-family: Mono; background: #313244; border: 1px solid #45475A; border-radius: 9px; padding: 7px 15px; }}
"""


def shoot(body, width, height):
    """The page as a picture, with a transparent background."""
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
        page, png = Path(tmp) / "page.html", Path(tmp) / "page.png"
        page.write_text(f"<!DOCTYPE html><meta charset=utf-8><style>{CSS}</style>{body}", encoding="utf-8")
        subprocess.run([EDGE, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--default-background-color=00000000",
                        "--allow-file-access-from-files", f"--user-data-dir={tmp}/profile", f"--window-size={width},{height}",
                        f"--screenshot={png}", page.as_uri()], stderr=subprocess.DEVNULL, check=True)
        return Image.open(png).convert("RGBA")


def ui(name, width, style=""):
    return f'<img class=ui src="{(SHOTS / (name + ".png")).as_uri()}" style="width:{width}px;{style}">'


def banner():
    w, h = 1600, 790
    steps = [("", 1200), ("b", 110), ("bl", 110), ("blu", 110), ("blur", 1700), ("blu", 45), ("bl", 45), ("b", 45), ("", 420),
             ("g", 110), ("gl", 110), ("glo", 110), ("glow", 1700), ("glo", 45), ("gl", 45), ("g", 45)]
    states = list(dict.fromkeys(q for q, _ in steps))
    page = "".join(f"""<div class=ink style="width:{w}px;height:{h}px">
      <div style="position:absolute;left:80px;top:196px;display:flex;align-items:center;gap:26px">
        <img src="{MARK}" width=112><span style="font:71px Archivo;letter-spacing:-.5px">AECONSOLE</span></div>
      <p style="position:absolute;left:84px;top:348px;font-size:39px;line-height:1.36;color:#CDD6F4">Every effect in After Effects,<br>a few letters away.</p>
      <p style="position:absolute;left:84px;top:500px;font-size:24px;color:#A6ADC8;display:flex;gap:12px;align-items:center"><kbd>Ctrl</kbd><kbd>Space</kbd><i>&rsaquo;</i>type<i>&rsaquo;</i><kbd>Enter</kbd></p>
      <div style="position:absolute;left:878px;top:66px">{ui("q_" + q, 660)}</div></div>""" for q in states)
    sheet = shoot(page, w, h * len(states))
    frames = {q: sheet.crop((0, i * h, w, (i + 1) * h)) for i, q in enumerate(states)}
    first, *rest = [frames[q] for q, _ in steps]
    first.save(OUT / "banner.webp", save_all=True, append_images=rest, duration=[d for _, d in steps], loop=0, quality=90, method=6)
    frames["blur"].save(ROOT / "docs/brand/aeconsole-banner.png", optimize=True)


def cards():
    # The save location shows a folder of whoever makes the pictures: that part is left out.
    frame = Image.open(SHOTS / "s-frame.png")
    frame.crop((348, 100, 1200, 522)).save(SHOTS / "frame.png")
    w, h = 1000, 640
    inner = {
        "search": f'<div style="position:absolute;left:150px;top:56px">{ui("q_blur", 700)}</div>',
        "keys": f'<div style="position:absolute;left:130px;top:104px">{ui("alias", 740)}</div><div style="position:absolute;left:130px;top:350px">{ui("shortcut", 740)}</div>',
        "frame": f'<div style="position:absolute;left:90px;top:116px">{ui("frame", 820)}</div>',
        "themes": f'<div style="position:absolute;left:120px;top:56px">{ui("s-app", 760)}</div>',
    }
    sheet = shoot("".join(f'<div class=ink style="width:{w}px;height:{h}px">{x}</div>' for x in inner.values()), w, h * len(inner))
    for i, name in enumerate(inner):
        sheet.crop((0, i * h, w, (i + 1) * h)).save(OUT / f"{name}.webp", quality=92, method=6)


def themes():
    names = {"catppuccin-mocha": "Catppuccin Mocha", "tokyo-night": "Tokyo Night", "rose-pine": "Rosé Pine", "nord": "Nord",
             "dracula": "Dracula", "gruvbox": "Gruvbox Dark", "one-dark": "One Dark", "catppuccin-latte": "Catppuccin Latte"}
    w, h = 1600, 690
    cells = "".join(f'<div>{ui("t_" + k, 356, "border-radius:10px;box-shadow:0 0 0 1px #45475A,0 14px 30px #0008")}<p style="margin-top:14px;text-align:center;font-size:20px;color:#A6ADC8">{v}</p></div>' for k, v in names.items())
    shoot(f'<div class=ink style="width:{w}px;height:{h}px;padding:56px 52px;display:grid;grid-template-columns:repeat(4,356px);gap:36px 24px">{cells}</div>', w, h).save(OUT / "palettes.webp", quality=92, method=6)


def setup():
    frames = []
    for f in sorted(glob.glob(str(FILM / "*.png"))):
        im = Image.open(f).convert("RGB")
        frames.append(im.resize((930, round(im.height * 930 / im.width)), Image.LANCZOS))
    # Equal frames in a row become one that lasts longer; the last one stays for a while.
    kept, times = [], []
    for im in frames:
        if kept and im.tobytes() == kept[-1].tobytes():
            times[-1] += 33
        else:
            kept.append(im)
            times.append(33)
    times[-1] += 2500
    kept[0].save(OUT / "setup.webp", save_all=True, append_images=kept[1:], duration=times, loop=0, quality=82, method=4)


OUT.mkdir(parents=True, exist_ok=True)
for draw in (banner, cards, themes, setup):
    draw()
for f in sorted(OUT.iterdir()):
    print(f"{f.stat().st_size // 1024:6} KB  {f.name}")
