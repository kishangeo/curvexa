"""Makes every icon the installers need from assets/curvexa-logo.png (1024 px).

Author: Kishan Tiwari <kishantiwari@iitkgp.ac.in>
Run: python packaging/make_icons.py   (needs Pillow)
"""
from pathlib import Path
from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
logo = Image.open(ROOT / "assets" / "curvexa-logo.png").convert("RGBA")


def sized(n):
    return logo.resize((n, n), Image.LANCZOS)


def save(img, rel):
    p = ROOT / "packaging" / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    img.save(p)


# Desktop installers (Windows NSIS, macOS, Linux).
for n in (32, 64, 128, 256, 512):
    save(sized(n), f"icons/{n}x{n}.png")
logo.save(ROOT / "packaging" / "icons" / "curvexa.icns", sizes=[(n, n) for n in (16, 32, 64, 128, 256, 512, 1024)])

# Microsoft Store (MSIX): logos at 100 % scale, plus the unplated taskbar icons.
for name, n in (("StoreLogo", 50), ("Square44x44Logo", 44), ("Square150x150Logo", 150), ("Square310x310Logo", 310)):
    save(sized(n), f"msix/Assets/{name}.png")
for n in (16, 24, 32, 48, 256):
    save(sized(n), f"msix/Assets/Square44x44Logo.targetsize-{n}_altform-unplated.png")


def banner(w, h, logo_h):
    img = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    img.alpha_composite(sized(logo_h), ((w - logo_h) // 2, (h - logo_h) // 2))
    return img


save(banner(310, 150, 120), "msix/Assets/Wide310x150Logo.png")
save(banner(620, 300, 220), "msix/Assets/SplashScreen.png")
print("icons written")
