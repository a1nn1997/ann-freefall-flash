#!/usr/bin/env python3
"""Generate the Ann Freefall-Flash app icon (camera wearing sunglasses + flash)."""
from pathlib import Path
import math
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

S = 2048  # working canvas (4x the 512px output)
OUT = 512
OUT_PATH = Path(__file__).resolve().parent.parent / "assets" / "ann-freefall-flash.png"


def lerp(c1, c2, t):
    return tuple(int(round(a + (b - a) * t)) for a, b in zip(c1, c2))


def linear_gradient(w, h, top, bottom, horizontal=False):
    if horizontal:
        t = np.linspace(0, 1, w)[None, :, None]
        arr = np.array(top)[None, None, :] * (1 - t) + np.array(bottom)[None, None, :] * t
        arr = np.repeat(arr, h, axis=0)
    else:
        t = np.linspace(0, 1, h)[:, None, None]
        arr = np.array(top)[None, None, :] * (1 - t) + np.array(bottom)[None, None, :] * t
        arr = np.repeat(arr, w, axis=1)
    return Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), "RGBA")


def radial_image(size, color, center, radius, strength=1.0):
    w = h = size
    y, x = np.ogrid[:h, :w]
    cx, cy = center
    d = np.sqrt((x - cx) ** 2 + (y - cy) ** 2) / radius
    falloff = np.clip(1.0 - d, 0, 1) ** 2 * strength
    arr = np.zeros((h, w, 4), dtype=np.float32)
    arr[..., 0] = color[0]
    arr[..., 1] = color[1]
    arr[..., 2] = color[2]
    arr[..., 3] = falloff * color[3]
    return Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), "RGBA")


def rounded_mask(w, h, radius, box=None):
    m = Image.new("L", (w, h), 0)
    d = ImageDraw.Draw(m)
    if box is None:
        box = (0, 0, w - 1, h - 1)
    d.rounded_rectangle(box, radius=radius, fill=255)
    return m


def paste_gradient_rrect(canvas, box, radius, top, bottom, horizontal=False, outline=None, outline_w=8):
    if len(box) == 2 and isinstance(box[0], tuple):
        (x0, y0), (x1, y1) = box
        box = (int(x0), int(y0), int(x1), int(y1))
    x0, y0, x1, y1 = [int(v) for v in box]
    w, h = x1 - x0 + 1, y1 - y0 + 1
    grad = linear_gradient(w, h, top, bottom, horizontal=horizontal)
    mask = Image.new("L", (w, h), 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, w - 1, h - 1), radius=radius, fill=255)
    canvas.paste(grad, (x0, y0), mask)
    if outline is not None:
        d = ImageDraw.Draw(canvas)
        d.rounded_rectangle(box, radius=radius, outline=outline, width=outline_w)


def rounded_gradient_ellipse(size, top, bottom):
    grad = linear_gradient(size, size, top, bottom)
    mask = Image.new("L", (size, size), 0)
    ImageDraw.Draw(mask).ellipse((0, 0, size - 1, size - 1), fill=255)
    out = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    out.paste(grad, (0, 0), mask)
    return out


def main():
    # ---------------- background ----------------
    base = linear_gradient(S, S, (27, 31, 44, 255), (9, 10, 15, 255))
    base = Image.alpha_composite(base, radial_image(S, (255, 107, 61, 150), (int(S * 0.78), int(S * 0.20)), 900))
    base = Image.alpha_composite(base, radial_image(S, (91, 155, 255, 130), (int(S * 0.18), int(S * 0.22)), 850))
    base = Image.alpha_composite(base, radial_image(S, (255, 138, 85, 90), (int(S * 0.22), int(S * 0.88)), 800))
    mask = rounded_mask(S, S, 460)
    bg = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    bg.paste(base, (0, 0), mask)

    # subtle inner border
    border = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    bd = ImageDraw.Draw(border)
    bd.rounded_rectangle((18, 18, S - 19, S - 19), radius=444, outline=(255, 255, 255, 36), width=10)
    bg = Image.alpha_composite(bg, border)

    # ---------------- freefall speed streaks ----------------
    streaks = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    sd = ImageDraw.Draw(streaks)
    streak_specs = [
        ((280, 1500), (620, 1160), 34, (255, 122, 69, 160)),
        ((470, 1780), (860, 1390), 22, (255, 158, 110, 110)),
        ((1330, 520), (1770, 80), 28, (141, 185, 255, 130)),
        ((1500, 760), (1860, 400), 18, (141, 185, 255, 95)),
        ((1480, 1620), (1770, 1330), 30, (255, 122, 69, 120)),
        ((180, 630), (460, 350), 18, (141, 185, 255, 85)),
    ]
    for p1, p2, w, col in streak_specs:
        sd.line([p1, p2], fill=col, width=w)
        r = w // 2
        for p in (p1, p2):
            sd.ellipse((p[0] - r, p[1] - r, p[0] + r, p[1] + r), fill=col)
    streaks = streaks.filter(ImageFilter.GaussianBlur(10))
    bg = Image.alpha_composite(bg, streaks)

    # ---------------- lightning bolt (behind camera, top-right) ----------------
    bolt_pts = [(1530, 150), (1310, 660), (1500, 660), (1300, 1080),
                (1760, 500), (1550, 500), (1770, 150)]
    glow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(glow).polygon(bolt_pts, fill=(255, 107, 61, 210))
    glow = glow.filter(ImageFilter.GaussianBlur(55))
    bg = Image.alpha_composite(bg, glow)
    bolt = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(bolt).polygon(bolt_pts, fill=(255, 190, 90, 255))
    # inner hotter core
    inner = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    cx = sum(p[0] for p in bolt_pts) / len(bolt_pts)
    cy = sum(p[1] for p in bolt_pts) / len(bolt_pts)
    inner_pts = [(int(cx + (x - cx) * 0.62), int(cy + (y - cy) * 0.62)) for x, y in bolt_pts]
    ImageDraw.Draw(inner).polygon(inner_pts, fill=(255, 240, 190, 255))
    bolt = Image.alpha_composite(bolt, inner.filter(ImageFilter.GaussianBlur(6)))
    bg = Image.alpha_composite(bg, bolt)

    # ---------------- camera layer ----------------
    cam = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    c = (S // 2, int(S * 0.53))

    def P(dx, dy):
        return (c[0] + dx, c[1] + dy)

    # soft shadow
    shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(shadow).rounded_rectangle(
        (P(-690, -430), P(690, 650)), radius=150, fill=(0, 0, 0, 190)
    )
    shadow = shadow.filter(ImageFilter.GaussianBlur(70))
    bg = Image.alpha_composite(bg, shadow)

    # top viewfinder bump
    paste_gradient_rrect(cam, (P(-360, -610), P(90, -400)), 78, (58, 66, 88, 255), (25, 28, 38, 255),
                         outline=(10, 11, 16, 255), outline_w=12)
    paste_gradient_rrect(cam, (P(-290, -590), P(20, -505)), 36, (17, 20, 29, 255), (34, 39, 53, 255))
    # shutter button
    ImageDraw.Draw(cam).ellipse((P(360, -560)[0], P(360, -560)[1], P(520, -400)[0], P(520, -400)[1]),
                                fill=(255, 107, 61, 255), outline=(120, 35, 15, 255), width=14)
    ImageDraw.Draw(cam).ellipse((P(392, -530)[0], P(392, -530)[1], P(470, -452)[0], P(470, -452)[1]),
                                fill=(255, 160, 116, 255))
    # tiny flash lamp top-right
    paste_gradient_rrect(cam, (P(540, -500), P(660, -410)), 26, (255, 232, 178, 255), (230, 150, 70, 255),
                         outline=(90, 55, 25, 255), outline_w=10)

    # camera body
    body_box = (P(-690, -420), P(690, 640))
    paste_gradient_rrect(cam, body_box, 150, (74, 84, 110, 255), (20, 23, 32, 255),
                         outline=(7, 8, 12, 255), outline_w=16)
    # body top highlight / orange accent stripe
    paste_gradient_rrect(cam, (P(-650, -385), P(650, -320)), 30, (255, 138, 85, 255), (255, 77, 46, 255))
    # bottom subtle edge light
    paste_gradient_rrect(cam, (P(-600, 575), P(600, 625)), 24, (60, 68, 90, 255), (17, 19, 26, 255))

    # left grip panel
    paste_gradient_rrect(cam, (P(-650, -250), P(-520, 560)), 62, (255, 122, 69, 255), (210, 60, 29, 255),
                         outline=(105, 30, 12, 255), outline_w=10)
    for i in range(5):
        y = P(0, -170 + i * 125)[1]
        ImageDraw.Draw(cam).rounded_rectangle((P(-615, 0)[0], y, P(-555, 0)[0], y + 58), radius=22,
                                               fill=(255, 166, 122, 110))

    # right side dial / speaker dots
    for i in range(3):
        for j in range(3):
            x = P(565 + j * 28, 0)[0]
            y = P(0, -180 + i * 28)[1]
            ImageDraw.Draw(cam).ellipse((x, y, x + 14, y + 14), fill=(12, 14, 20, 255))

    # ---------------- sunglasses ----------------
    glass_y = -128
    for side in (-1, 1):
        x0 = P(side * 360 - 190, glass_y - 88)[0]
        x1 = P(side * 360 + 190, glass_y + 88)[0]
        y0 = P(0, glass_y - 88)[1]
        y1 = P(0, glass_y + 88)[1]
        # frame
        ImageDraw.Draw(cam).rounded_rectangle((x0 - 14, y0 - 14, x1 + 14, y1 + 14), radius=78,
                                               fill=(5, 6, 9, 255))
        # lens gradient
        paste_gradient_rrect(cam, (x0, y0, x1, y1), 64, (36, 43, 60, 255), (8, 10, 15, 255))
        # glossy diagonal reflection clipped to lens
        lens_mask = rounded_mask(x1 - x0 + 1, y1 - y0 + 1, 64)
        refl = Image.new("RGBA", (x1 - x0 + 1, y1 - y0 + 1), (0, 0, 0, 0))
        rd = ImageDraw.Draw(refl)
        w = x1 - x0 + 1
        h = y1 - y0 + 1
        rd.polygon([(int(w * 0.05), int(h * 0.55)), (int(w * 0.35), 0),
                    (int(w * 0.55), 0), (int(w * 0.05), int(h * 0.82))],
                   fill=(255, 160, 110, 105))
        rd.polygon([(int(w * 0.58), int(h * 0.12)), (int(w * 0.70), 0),
                    (int(w * 0.78), 0), (int(w * 0.58), int(h * 0.30))],
                   fill=(141, 185, 255, 115))
        cam.paste(refl, (x0, y0), lens_mask)
        # small glint
        ImageDraw.Draw(cam).ellipse((x0 + int(w * 0.14), y0 + int(h * 0.18),
                                     x0 + int(w * 0.30), y0 + int(h * 0.34)),
                                    fill=(255, 255, 255, 190))
    # bridge
    ImageDraw.Draw(cam).rounded_rectangle((P(-70, glass_y - 38), P(70, glass_y + 8)), radius=22,
                                           fill=(5, 6, 9, 255))
    # arms
    ImageDraw.Draw(cam).line([P(-540, glass_y - 52), P(-680, glass_y - 86)], fill=(5, 6, 9, 255), width=38)
    ImageDraw.Draw(cam).line([P(540, glass_y - 52), P(680, glass_y - 86)], fill=(5, 6, 9, 255), width=38)
    for s in (-1, 1):
        p = P(s * 680, glass_y - 86)
        ImageDraw.Draw(cam).ellipse((p[0] - 20, p[1] - 20, p[0] + 20, p[1] + 20), fill=(5, 6, 9, 255))

    # ---------------- big camera lens (mouth / lens) ----------------
    lens_center = P(40, 250)
    # outer metal ring
    def circle_layer(radius, top, bottom):
        size = radius * 2
        layer = rounded_gradient_ellipse(size, top, bottom)
        cam.alpha_composite(layer, (lens_center[0] - radius, lens_center[1] - radius))

    circle_layer(320, (88, 98, 126, 255), (22, 25, 36, 255))
    # subtle metal ring outline
    ImageDraw.Draw(cam).ellipse(
        (lens_center[0] - 320, lens_center[1] - 320, lens_center[0] + 320, lens_center[1] + 320),
        outline=(8, 9, 13, 255), width=16)
    circle_layer(276, (255, 148, 92, 255), (232, 68, 34, 255))
    circle_layer(246, (14, 16, 24, 255), (31, 36, 50, 255))
    circle_layer(212, (20, 48, 100, 255), (11, 18, 38, 255))
    # blue/purple reflection inside glass
    glow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    gd.ellipse((lens_center[0] - 180, lens_center[1] - 180, lens_center[0] + 100, lens_center[1] + 60),
               fill=(80, 155, 255, 150))
    gd.ellipse((lens_center[0] - 20, lens_center[1] - 20, lens_center[0] + 160, lens_center[1] + 150),
               fill=(160, 90, 255, 90))
    gd.ellipse((lens_center[0] - 150, lens_center[1] + 40, lens_center[0] + 40, lens_center[1] + 190),
               fill=(0, 0, 0, 140))
    glass_mask = Image.new("L", (S, S), 0)
    ImageDraw.Draw(glass_mask).ellipse(
        (lens_center[0] - 206, lens_center[1] - 206, lens_center[0] + 206, lens_center[1] + 206), fill=255)
    glow = glow.filter(ImageFilter.GaussianBlur(50))
    masked = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    masked.paste(glow, (0, 0), glass_mask)
    cam = Image.alpha_composite(cam, masked)
    # glass rim highlight
    ImageDraw.Draw(cam).arc(
        (lens_center[0] - 200, lens_center[1] - 200, lens_center[0] + 200, lens_center[1] + 200),
        195, 310, fill=(185, 215, 255, 190), width=18)
    ImageDraw.Draw(cam).ellipse(
        (lens_center[0] - 178, lens_center[1] - 148, lens_center[0] - 92, lens_center[1] - 62),
        fill=(255, 255, 255, 185))
    ImageDraw.Draw(cam).ellipse(
        (lens_center[0] + 80, lens_center[1] + 95, lens_center[0] + 130, lens_center[1] + 145),
        fill=(141, 185, 255, 150))

    # small "flash" orange badge near bottom-right of camera
    badge = P(560, 520)
    ImageDraw.Draw(cam).ellipse((badge[0] - 92, badge[1] - 92, badge[0] + 92, badge[1] + 92),
                                fill=(255, 107, 61, 255), outline=(105, 30, 12, 255), width=12)
    # tiny white lightning in badge
    bp = [(badge[0] + 8, badge[1] - 62), (badge[0] - 30, badge[1] + 6),
          (badge[0] - 2, badge[1] + 6), (badge[0] - 12, badge[1] + 62),
          (badge[0] + 38, badge[1] - 12), (badge[0] + 6, badge[1] - 12)]
    ImageDraw.Draw(cam).polygon(bp, fill=(255, 255, 255, 255))

    # rotate the camera slightly for a freefall tilt
    cam = cam.rotate(-8, resample=Image.BICUBIC, center=c)
    bg = Image.alpha_composite(bg, cam)

    # ---------------- sparkles in front ----------------
    sp = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    sd = ImageDraw.Draw(sp)

    def sparkle(cx, cy, r, col):
        pts = []
        for i in range(8):
            ang = i * math.pi / 4
            rad = r if i % 2 == 0 else r * 0.28
            pts.append((cx + math.cos(ang) * rad, cy + math.sin(ang) * rad))
        sd.polygon(pts, fill=col)

    sparkle(335, 390, 46, (255, 232, 180, 230))
    sparkle(1740, 1080, 38, (185, 215, 255, 225))
    sparkle(1560, 250, 26, (255, 255, 255, 210))
    sparkle(240, 1250, 24, (255, 166, 122, 200))
    bg = Image.alpha_composite(bg, sp)

    # ---------------- downsample and save ----------------
    out = bg.resize((OUT, OUT), Image.LANCZOS)
    OUT_PATH.parent.mkdir(parents=True, exist_ok=True)
    out.save(OUT_PATH, "PNG")
    print(f"wrote {OUT_PATH} ({out.size[0]}x{out.size[1]})")


if __name__ == "__main__":
    main()
