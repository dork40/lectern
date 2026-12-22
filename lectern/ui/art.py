"""Everything Lectern draws itself: the clip-on reading light and the scenes on books without a cover.

Plain cairo functions with no widgets, so they can be tested and rendered to files.
"""
import hashlib
import math
import random
from dataclasses import dataclass


def rgb(hex_colour):
    return tuple(int(hex_colour[i:i + 2], 16) / 255 for i in (1, 3, 5))


def mix(a, b, t):
    return tuple(x + (y - x) * t for x, y in zip(a, b))


def luminance(c):
    lin = [x / 12.92 if x <= 0.03928 else ((x + 0.055) / 1.055) ** 2.4 for x in c[:3]]
    return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]


def contrast(a, b):
    hi, lo = sorted((luminance(a), luminance(b)), reverse=True)
    return (hi + 0.05) / (lo + 0.05)


def rounded_rect(cr, x, y, w, h, r):
    r = min(r, w / 2, h / 2)
    cr.new_sub_path()
    cr.arc(x + w - r, y + r, r, -math.pi / 2, 0)
    cr.arc(x + w - r, y + h - r, r, 0, math.pi / 2)
    cr.arc(x + r, y + h - r, r, math.pi / 2, math.pi)
    cr.arc(x + r, y + r, r, math.pi, 1.5 * math.pi)
    cr.close_path()


# --------------------------------------------------------------------------- #
# The reading light
# --------------------------------------------------------------------------- #

LAMP_ROOM = 0.26      # height above the cover the lamp needs, as a share of the cover's width


def draw_lamp(cr, size, glow, shade, metal, light, radius=10, cover=True):
    """A light clipped to the top edge of a cover ``size`` wide. The cover's top is at LAMP_ROOM * size.

    glow: 0 (off) to 1 (on). shade/metal/light: rgb tuples, so the lamp follows the theme.
    """
    top = LAMP_ROOM * size
    s = size
    head = (0.50 * s, top * 0.36)
    tilt = math.radians(14)

    if cover:                                   # light falling on the cover
        import cairo
        cr.save()
        rounded_rect(cr, 0, top, s, s, radius)
        cr.clip()
        if glow > 0.01:
            pool = cairo.RadialGradient(0.42 * s, top, 0.02 * s, 0.36 * s, top + 0.34 * s, 0.78 * s)
            pool.add_color_stop_rgba(0, *light, 0.55 * glow)
            pool.add_color_stop_rgba(0.45, *light, 0.20 * glow)
            pool.add_color_stop_rgba(1, *light, 0)
            cr.set_source(pool)
            cr.paint()
        cr.set_source_rgba(0, 0, 0, 0.16 * (1 - glow))
        cr.paint()
        cr.restore()

    # neck: from the clip, up and over to the head
    cr.set_line_cap(1)
    cr.set_line_width(max(2.0, 0.021 * s))
    cr.set_source_rgb(*metal)
    cr.move_to(0.83 * s, top - 0.02 * s)
    cr.curve_to(0.87 * s, top * 0.10, 0.70 * s, -top * 0.02, head[0] + 0.045 * s, head[1] - 0.045 * s)
    cr.stroke()

    # clip, biting over the edge of the book
    cr.set_source_rgb(*mix(shade, (0, 0, 0), 0.22))
    rounded_rect(cr, 0.775 * s, top - 0.045 * s, 0.11 * s, 0.10 * s, 0.022 * s)
    cr.fill()
    cr.set_source_rgb(*shade)
    rounded_rect(cr, 0.775 * s, top - 0.045 * s, 0.11 * s, 0.055 * s, 0.022 * s)
    cr.fill()

    # head: a tilted shade with the bulb showing underneath
    cr.save()
    cr.translate(*head)
    cr.rotate(tilt)
    if glow > 0.01:
        import cairo
        halo = cairo.RadialGradient(0, 0.075 * s, 0, 0, 0.075 * s, 0.19 * s)
        halo.add_color_stop_rgba(0, *light, 0.55 * glow)
        halo.add_color_stop_rgba(1, *light, 0)
        cr.set_source(halo)
        cr.arc(0, 0.075 * s, 0.19 * s, 0, 2 * math.pi)
        cr.fill()
    cr.set_source_rgb(*mix(mix(metal, (0.5, 0.5, 0.5), 0.3), mix(light, (1, 1, 1), 0.45), glow))
    cr.save()
    cr.translate(0, 0.062 * s)
    cr.scale(1, 0.42)
    cr.arc(0, 0, 0.085 * s, 0, 2 * math.pi)
    cr.restore()
    cr.fill()
    cr.set_source_rgb(*shade)
    cr.move_to(-0.125 * s, 0.062 * s)
    cr.curve_to(-0.12 * s, -0.02 * s, -0.06 * s, -0.062 * s, 0, -0.062 * s)
    cr.curve_to(0.06 * s, -0.062 * s, 0.12 * s, -0.02 * s, 0.125 * s, 0.062 * s)
    cr.close_path()
    cr.fill()
    cr.set_source_rgba(1, 1, 1, 0.22)           # a highlight along the shoulder
    cr.set_line_width(max(1.0, 0.012 * s))
    cr.move_to(-0.088 * s, 0.022 * s)
    cr.curve_to(-0.078 * s, -0.012 * s, -0.052 * s, -0.032 * s, -0.028 * s, -0.038 * s)
    cr.stroke()
    cr.restore()


def draw_open_book(cr, x, y, w, page, edge, line):
    """An open book lying flat, for pages with nothing to show yet."""
    h = w * 0.36
    cr.set_source_rgb(*edge)
    cr.move_to(x, y + h * 0.18)
    cr.line_to(x, y + h)
    cr.curve_to(x + w * 0.2, y + h * 0.86, x + w * 0.38, y + h * 0.92, x + w / 2, y + h * 1.12)
    cr.curve_to(x + w * 0.62, y + h * 0.92, x + w * 0.8, y + h * 0.86, x + w, y + h)
    cr.line_to(x + w, y + h * 0.18)
    cr.close_path()
    cr.fill()
    for side in (-1, 1):
        cx = x + w / 2
        cr.set_source_rgb(*(page if side < 0 else mix(page, edge, 0.10)))
        cr.move_to(cx, y + h * 0.20)
        cr.curve_to(cx + side * w * 0.12, y - h * 0.02, cx + side * w * 0.30, y - h * 0.04, cx + side * w * 0.46, y + h * 0.08)
        cr.line_to(cx + side * w * 0.46, y + h * 0.84)
        cr.curve_to(cx + side * w * 0.30, y + h * 0.72, cx + side * w * 0.12, y + h * 0.76, cx, y + h * 0.98)
        cr.close_path()
        cr.fill()
        cr.set_source_rgba(*line, 0.55)
        cr.set_line_width(max(1.4, w * 0.011))
        for i in range(4):
            yy = y + h * (0.24 + i * 0.13)
            end = 0.40 if i < 3 else 0.26
            cr.move_to(cx + side * w * 0.07, yy + h * 0.02)
            cr.curve_to(cx + side * w * 0.16, yy - h * 0.10, cx + side * w * 0.28, yy - h * 0.11,
                        cx + side * w * end, yy - h * (0.07 if i < 3 else 0.10))
            cr.stroke()


# --------------------------------------------------------------------------- #
# Scenes for books without a cover
# --------------------------------------------------------------------------- #

@dataclass(frozen=True)
class Ink:
    sky: tuple
    far: tuple
    near: tuple
    spot: tuple
    text: tuple


def _ink(*colours):
    return Ink(*(rgb(c) for c in colours))


INKS = (
    _ink("#F3D9B1", "#D98E5F", "#7C3B3A", "#FFF6E3", "#4A2028"),
    _ink("#24365E", "#3E5F8A", "#16223F", "#F7C85A", "#F6EEDC"),
    _ink("#BFDCD0", "#6FA596", "#23534D", "#F0785A", "#173B38"),
    _ink("#5B2F4E", "#8D4A62", "#33182E", "#F5A65B", "#FBE9D8"),
    _ink("#F0C24B", "#D8872F", "#6B3320", "#FFF3D0", "#47210F"),
    _ink("#C9D7EA", "#8AA3C8", "#36486E", "#E8604C", "#24324F"),
    _ink("#1F4D45", "#33786A", "#11302C", "#F2C66D", "#F1F0DE"),
    _ink("#EFC4B4", "#C97F78", "#5A2E45", "#FDF1E2", "#48213A"),
)


def _hills(cr, w, h, y, amp, rnd, colour):
    cr.set_source_rgb(*colour)
    cr.move_to(0, h)
    x, last = -0.1, y + rnd.uniform(-amp, amp)
    cr.line_to(0, last * h)
    while x < 1.05:
        nx, ny = x + rnd.uniform(0.24, 0.36), y + rnd.uniform(-amp, amp)
        mid = (x + nx) / 2 * w
        cr.curve_to(mid, last * h, mid, ny * h, nx * w, ny * h)
        x, last = nx, ny
    cr.line_to(w * 1.4, h)
    cr.close_path()
    cr.fill()


def _waves(cr, w, h, y, colour, n=6, amp=0.02, shift=0.0):
    cr.set_source_rgb(*colour)
    step = w / n
    x = -step * (1 + shift)
    cr.move_to(x, y * h)
    while x < w:
        cr.curve_to(x + step * 0.3, (y - amp * 1.4) * h, x + step * 0.7, (y - amp * 1.4) * h, x + step, y * h)
        x += step
    cr.line_to(w + step, h)
    cr.line_to(-step * 2, h)
    cr.close_path()
    cr.fill()


def _disc(cr, x, y, r, colour, alpha=1.0):
    cr.set_source_rgba(*colour, alpha)
    cr.arc(x, y, r, 0, 2 * math.pi)
    cr.fill()


def _poly(cr, colour, *pts):
    cr.set_source_rgb(*colour)
    cr.move_to(*pts[0])
    for p in pts[1:]:
        cr.line_to(*p)
    cr.close_path()
    cr.fill()


def _pine(cr, x, y, s, colour):
    for i in range(3):
        k = 0.30 + i * 0.16
        top = y - s + i * s * 0.24
        _poly(cr, colour, (x, top), (x + s * k, top + s * 0.40), (x - s * k, top + s * 0.40))
    cr.rectangle(x - s * 0.05, y - s * 0.2, s * 0.10, s * 0.25)
    cr.fill()


def scene_lighthouse(cr, w, h, ink, rnd):
    x = w * rnd.choice((0.30, 0.70))
    cr.set_source_rgba(*ink.spot, 0.28)
    d = 1 if x < w / 2 else -1
    cr.move_to(x, h * 0.50)
    cr.line_to(x + d * w, h * 0.38)
    cr.line_to(x + d * w, h * 0.66)
    cr.close_path()
    cr.fill()
    _poly(cr, ink.far, (x - w * .045, h * .54), (x + w * .045, h * .54), (x + w * .075, h * .88), (x - w * .075, h * .88))
    _poly(cr, ink.text, (x - w * .054, h * .64), (x + w * .054, h * .64), (x + w * .061, h * .72), (x - w * .061, h * .72))
    cr.set_source_rgb(*ink.spot)
    cr.rectangle(x - w * .034, h * .475, w * .068, h * .065)
    cr.fill()
    _poly(cr, ink.near, (x - w * .05, h * .478), (x, h * .42), (x + w * .05, h * .478))
    _waves(cr, w, h, .85, ink.near)
    _waves(cr, w, h, .92, mix(ink.near, ink.far, .35), shift=.5)


def scene_cottage(cr, w, h, ink, rnd):
    _disc(cr, w * rnd.uniform(.68, .82), h * .55, w * .075, ink.spot)
    _hills(cr, w, h, .70, .05, rnd, ink.far)
    _hills(cr, w, h, .84, .025, rnd, ink.near)
    x = w * rnd.uniform(.22, .48)
    body = mix(ink.near, ink.text, .0)
    cr.set_source_rgb(*mix(ink.far, ink.sky, .55))
    cr.rectangle(x, h * .70, w * .20, h * .14)
    cr.fill()
    _poly(cr, body, (x - w * .03, h * .705), (x + w * .10, h * .60), (x + w * .23, h * .705))
    cr.rectangle(x + w * .15, h * .60, w * .032, h * .08)
    cr.fill()
    cr.set_source_rgb(*ink.spot)
    cr.rectangle(x + w * .035, h * .745, w * .045, h * .045)
    cr.fill()
    cr.set_source_rgb(*body)
    cr.rectangle(x + w * .12, h * .755, w * .045, h * .085)
    cr.fill()


def scene_city(cr, w, h, ink, rnd):
    for layer, (colour, base) in enumerate(((ink.far, .54), (ink.near, .66))):
        x = -0.02
        while x < 1:
            bw = rnd.uniform(.11, .19)
            top = base + rnd.uniform(-.05, .10)
            cr.set_source_rgb(*colour)
            cr.rectangle(x * w, top * h, bw * w + 1, h)
            cr.fill()
            if layer:
                cr.set_source_rgb(*ink.spot)
                for r in range(5):
                    for c in range(2):
                        if rnd.random() < .45:
                            cr.rectangle((x + bw * (.2 + c * .38)) * w, (top + .04 + r * .065) * h, bw * .2 * w, .03 * h)
                            cr.fill()
            x += bw


def scene_pines(cr, w, h, ink, rnd):
    _disc(cr, w * rnd.uniform(.25, .75), h * .56, w * .12, ink.spot)
    for i in range(7):
        _pine(cr, w * (i / 6 + rnd.uniform(-.03, .03)), h * .86, h * rnd.uniform(.20, .30), ink.far)
    for i in range(6):
        _pine(cr, w * (i / 5 + rnd.uniform(-.05, .05)), h * .97, h * rnd.uniform(.20, .32), ink.near)
    cr.rectangle(0, h * .955, w, h * .05)
    cr.fill()


def scene_boat(cr, w, h, ink, rnd):
    x, y = w * rnd.uniform(.38, .62), h * .82
    _disc(cr, w * .5, h * .74, w * .23, mix(ink.sky, ink.spot, .55))
    _poly(cr, ink.spot, (x + w * .012, h * .50), (x + w * .012, h * .74), (x + w * .15, h * .74))
    _poly(cr, mix(ink.spot, ink.far, .35), (x - w * .012, h * .55), (x - w * .012, h * .74), (x - w * .10, h * .74))
    _poly(cr, ink.text, (x - w * .16, h * .765), (x + w * .18, h * .765), (x + w * .12, y + h * .04), (x - w * .11, y + h * .04))
    _waves(cr, w, h, .84, ink.far)
    _waves(cr, w, h, .91, ink.near, shift=.4)


def scene_peaks(cr, w, h, ink, rnd):
    a, b = rnd.uniform(.22, .36), rnd.uniform(.64, .80)
    for cx, top, half, colour in ((a, .56, .36, ink.far), (b, .47, .46, mix(ink.far, ink.near, .35))):
        _poly(cr, colour, ((cx - half) * w, h), (cx * w, top * h), ((cx + half) * w, h))
        k = .24
        _poly(cr, ink.spot, (cx * w, top * h), ((cx + half * k) * w, (top + (1 - top) * k) * h),
              ((cx + half * .08) * w, (top + (1 - top) * k * .72) * h), ((cx - half * .06) * w, (top + (1 - top) * k * 1.1) * h),
              ((cx - half * k) * w, (top + (1 - top) * k) * h))
    _hills(cr, w, h, .90, .025, rnd, ink.near)


def scene_street(cr, w, h, ink, rnd):
    x = w * rnd.choice((.28, .72))
    cr.set_source_rgb(*ink.near)
    cr.rectangle(0, h * .90, w, h * .1)
    cr.fill()
    cr.set_source_rgba(*ink.spot, .30)
    cr.move_to(x, h * .52)
    cr.line_to(x + w * .24, h * .90)
    cr.line_to(x - w * .24, h * .90)
    cr.close_path()
    cr.fill()
    cr.set_source_rgb(*ink.near)
    cr.rectangle(x - w * .012, h * .53, w * .024, h * .38)
    cr.fill()
    _poly(cr, ink.spot, (x - w * .04, h * .47), (x + w * .04, h * .47), (x + w * .028, h * .55), (x - w * .028, h * .55))
    _poly(cr, ink.near, (x - w * .055, h * .475), (x, h * .43), (x + w * .055, h * .475))
    d = -1 if x > w / 2 else 1                      # a bench under it
    bx = x + d * w * .30
    cr.set_source_rgb(*ink.far)
    for yy in (.74, .775, .83):
        cr.rectangle(bx - w * .12, h * yy, w * .24, h * .02)
        cr.fill()
    for k in (-.09, .075):
        cr.rectangle(bx + w * k, h * .74, w * .016, h * .16)
        cr.fill()


def scene_planet(cr, w, h, ink, rnd):
    for _ in range(26):
        _disc(cr, rnd.random() * w, h * rnd.uniform(.42, .98), w * rnd.uniform(.003, .008), ink.spot, .8)
    x, y, r = w * rnd.uniform(.40, .60), h * .73, w * .17
    _disc(cr, x, y, r, ink.far)
    cr.save()
    cr.arc(x, y, r, 0, 2 * math.pi)
    cr.clip()
    cr.set_source_rgb(*mix(ink.far, ink.near, .45))
    for k in (-.45, .05, .5):
        cr.rectangle(x - r, y + r * k, 2 * r, r * .2)
        cr.fill()
    cr.restore()
    cr.save()
    cr.translate(x, y)
    cr.rotate(-.35)
    cr.scale(1, .28)
    cr.arc(0, 0, r * 1.62, math.radians(-28), math.radians(208))
    cr.restore()
    cr.set_line_width(w * .026)
    cr.set_source_rgb(*ink.spot)
    cr.stroke()
    _disc(cr, w * .84, h * .55, w * .032, ink.spot)


def scene_wire(cr, w, h, ink, rnd):
    cr.set_line_width(max(1.0, w * .009))
    cr.set_source_rgb(*ink.near)
    lines = ((.58, .64), (.70, .75))
    for y, sag in lines:
        cr.move_to(0, h * y)
        cr.curve_to(w * .3, h * sag, w * .7, h * sag, w, h * y)
        cr.stroke()
    spots = rnd.sample([i / 8 for i in range(1, 8)], 4)
    for i, t in enumerate(spots):
        y, sag = lines[i % 2]
        by = (y + (sag - y) * 3 * t * (1 - t)) * h
        bx, s, d = t * w, w * .062, rnd.choice((-1, 1))
        colour = ink.spot if i == 0 else ink.text
        cr.set_source_rgb(*colour)
        cr.save()
        cr.translate(bx, by - s * .78)
        cr.rotate(d * .5)
        cr.scale(1.25, .85)
        cr.arc(0, 0, s * .72, 0, 2 * math.pi)
        cr.restore()
        cr.fill()
        _disc(cr, bx + d * s * .75, by - s * 1.35, s * .44, colour)
        _poly(cr, colour, (bx + d * s * 1.1, by - s * 1.5), (bx + d * s * 1.62, by - s * 1.28), (bx + d * s * 1.1, by - s * 1.12))
        _poly(cr, colour, (bx - d * s * .5, by - s * .9), (bx - d * s * 1.7, by - s * .12), (bx - d * s * .4, by - s * .3))
    _hills(cr, w, h, .92, .03, rnd, ink.far)


def scene_desert(cr, w, h, ink, rnd):
    _disc(cr, w * rnd.uniform(.3, .7), h * .62, w * .14, ink.spot)
    _hills(cr, w, h, .76, .03, rnd, ink.far)
    _hills(cr, w, h, .90, .02, rnd, ink.near)
    x, d = w * rnd.choice((.24, .76)), rnd.choice((-1, 1))
    cr.set_source_rgb(*ink.text)
    cr.set_line_cap(1)
    cr.set_line_join(1)
    cr.set_line_width(w * .055)
    cr.move_to(x, h * .92)
    cr.line_to(x, h * .57)
    cr.stroke()
    cr.set_line_width(w * .040)
    for side, y in ((d, .76), (-d, .70)):
        cr.move_to(x, h * y)
        cr.line_to(x + side * w * .085, h * y)
        cr.line_to(x + side * w * .085, h * (y - .085))
        cr.stroke()


SCENES = (scene_lighthouse, scene_cottage, scene_city, scene_pines, scene_boat, scene_peaks, scene_street,
          scene_planet, scene_wire, scene_desert)


def scene_for(title, author):
    """(scene, ink, seed) for a book: always the same for the same title and author."""
    n = int(hashlib.md5(f"{title}|{author}".encode()).hexdigest()[:12], 16)
    return SCENES[n % len(SCENES)], INKS[(n // 97) % len(INKS)], n


def draw_scene(cr, w, h, title, author):
    """Paint the picture; returns the ink so the caller can set the title in a colour that reads on it."""
    scene, ink, seed = scene_for(title, author)
    cr.set_source_rgb(*ink.sky)
    cr.paint()
    cr.save()
    cr.rectangle(0, 0, w, h)
    cr.clip()
    scene(cr, w, h, ink, random.Random(seed))
    cr.restore()
    return ink
