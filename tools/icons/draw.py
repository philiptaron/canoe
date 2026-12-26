#!/usr/bin/env python3
"""Draws the symbolic icons in contrib/icons from the pixel maps next to this file.

    tools/icons/draw.py

hicolor.txt holds the icons of contrib/icons/hicolor. The icon theme contrib/icons/canoe-win3x has
those and the ones in canoe-win3x/*.txt, each in two sizes. The one in 16 is the map as it is. The
one in 32, for anything from 24 pixels up, has twice the pixels, smoother curves and a shadow.

An icon is its name on a line of its own, followed by 16 rows of 16 pixels:

    #  ink
    .  nothing
    o  nothing, and in an overlay, erases what is below

An icon can also be made from others, which may come later or be in another file:

    name = other                 the same drawing
    name = flip-x other          mirrored left to right (flip-y, transpose)
    name = up up other           moved up two pixels (down, left, right)
    name = other + badge         badge drawn over other
    name = other - shape         other with shape cut out

The 32 drawing can have a map of its own, for round shapes and for strokes that need half pixels.
It is 32 rows of 32 pixels, after the name and @32. Moves still count in pixels of the small map.

Names starting with _ are parts for other icons and get no file. Lines starting with ; are
comments. The -symbolic at the end of every icon's name is left out of the maps. Icons for
right-to-left text end in -rtl here, and get files named both -symbolic-rtl and -rtl-symbolic, as
in Adwaita.
"""

import itertools
import pathlib
import re
import sys

SIZE = 16
HERE = pathlib.Path(__file__).resolve().parent
ICONS = HERE.parent.parent / "contrib" / "icons"

# How much ink the shadow gets. On silver, black at a third is #808080, the gray of the shadow in
# assets/icons/close.svg.
SHADOW = 0.333

# Ends the name of a map for the 32 drawing.
FINE = " @32"

MOVES = {
    "flip-x": lambda rows: [row[::-1] for row in rows],
    "flip-y": lambda rows: rows[::-1],
    "transpose": lambda rows: ["".join(column) for column in zip(*rows)],
    "up": lambda rows: rows[step(rows) :] + blank(rows)[: step(rows)],
    "down": lambda rows: blank(rows)[: step(rows)] + rows[: -step(rows)],
    "left": lambda rows: [row[step(rows) :] + "." * step(rows) for row in rows],
    "right": lambda rows: ["." * step(rows) + row[: -step(rows)] for row in rows],
}


def step(rows):
    """How many pixels of this map make one of the small map."""
    return len(rows) // SIZE


def blank(rows):
    return ["." * len(rows)] * len(rows)


def parse(path):
    """Reads a file of maps into a dict of rows (a list) or a recipe (a string) by name."""
    icons = {}
    lines = [line.rstrip() for line in path.read_text().splitlines()]
    lines = [line for line in lines if line and not line.startswith(";")]
    while lines:
        name, _, recipe = (part.strip() for part in lines.pop(0).partition("="))
        if name in icons:
            sys.exit(f"{path.name}: {name} is drawn twice")
        if recipe:
            icons[name] = recipe
            continue
        size = 2 * SIZE if name.endswith(FINE) else SIZE
        rows, lines = lines[:size], lines[size:]
        if len(rows) != size or any(len(row) != size or set(row) - set("#.o") for row in rows):
            sys.exit(f"{path.name}: {name} is not {size} rows of {size} pixels")
        icons[name] = rows
    return icons


def resolve(icons, name, fine=False):
    """The rows of an icon, following its recipe. With `fine`, those of the 32 drawing."""
    recipe = icons[name]
    if isinstance(recipe, list):
        if not fine:
            return recipe
        return icons.get(name + FINE) or enlarge(recipe)
    drawing = None
    for operator, moves, source in re.findall(r"(?:^|([+-]) )((?:\S+ )*?)(\S+)(?= [+-] |$)", recipe):
        layer = resolve(icons, source, fine)
        for move in reversed(moves.split()):
            layer = MOVES[move](layer)
        if operator == "-":
            layer = [row.replace("#", "o") for row in layer]
        drawing = overlay(drawing, layer) if drawing else layer
    return drawing


def overlay(rows, layer):
    return [
        "".join(above if above != "." else below for below, above in zip(*pair))
        for pair in zip(rows, layer)
    ]


def enlarge(rows):
    """The drawing at twice the size, with the corners of staircases cut to smooth its curves.

    A corner is part of a staircase when one of its sides is a single pixel long and the next step
    follows. Other corners stay square: those of boxes, and the ends of strokes. The outside of a
    step is trimmed and its inside is filled, so outlines keep their weight.
    """

    def ink(y, x):
        return 0 <= y < len(rows) and 0 <= x < len(rows) and rows[y][x] == "#"

    def is_step(y, x, along, facing):
        """Whether the side of a pixel is one pixel long, with the next step right after it."""
        (down, right), (out_y, out_x) = along, facing
        return ink(y + down + out_y, x + right + out_x) == ink(y, x)

    large = [[pixel for pixel in row for _ in range(2)] for row in rows for _ in range(2)]
    for y, x, v, h in itertools.product(range(len(rows)), range(len(rows)), (-1, 1), (-1, 1)):
        color = ink(y, x)
        if color in (ink(y + v, x), ink(y, x + h)):
            continue
        if color and not (ink(y - v, x) or ink(y, x - h)):
            continue  # Trimming the pixels of a thin diagonal would break it up.
        if is_step(y, x, (0, -h), (v, 0)) or is_step(y, x, (-v, 0), (0, h)):
            outside = rows[y + v][x] if 0 <= y + v < len(rows) else "."
            large[2 * y + (v > 0)][2 * x + (h > 0)] = outside if color else "#"
    return ["".join(row) for row in large]


def shadow(rows):
    """What the drawing covers when moved a pixel down and to the right, without the drawing."""
    empty = "." * len(rows)
    moved = [empty] + ["." + row[:-1] for row in rows[:-1]]
    return [
        "".join("#" if below == "#" and above != "#" else "." for below, above in zip(*pair))
        for pair in zip(moved, rows)
    ]


def rectangles(rows):
    """Covers the ink with rectangles: runs in a row, joined with equal runs below them."""
    found, growing = [], {}
    for y, row in enumerate(rows + ["." * len(rows)]):
        runs = {(run.start(), len(run.group())) for run in re.finditer("#+", row)}
        for run in [run for run in growing if run not in runs]:
            top = growing.pop(run)
            found.append((top, run[0], run[1], y - top))
        for run in runs:
            growing.setdefault(run, y)
    return sorted(found)


def path(rows, attributes=""):
    d = "\n           ".join(f"M{x} {y}h{w}v{h}h-{w}z" for y, x, w, h in rectangles(rows))
    return f'  <path d="{d}" fill="black"{attributes}/>\n'


def svg(size, *paths):
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" '
        f'viewBox="0 0 {size} {size}">\n{"".join(paths)}</svg>\n'
    )


def small(icons, name):
    return svg(SIZE, path(resolve(icons, name)))


def large(icons, name):
    rows = resolve(icons, name, fine=True)
    return svg(2 * SIZE, path(shadow(rows), f' fill-opacity="{SHADOW}"'), path(rows))


def file_names(name):
    base = name.removesuffix("-rtl")
    if base == name:
        return [f"{name}-symbolic.svg"]
    return [f"{base}-symbolic-rtl.svg", f"{base}-rtl-symbolic.svg"]


def write(directory, icons, draw):
    """Fills a directory with the icons, and removes any it had that are gone from the maps."""
    drawn = {
        file: draw(icons, name)
        for name in icons
        if not name.startswith("_") and not name.endswith(FINE)
        for file in file_names(name)
    }
    directory.mkdir(parents=True, exist_ok=True)
    for old in directory.glob("*.svg"):
        if old.name not in drawn:
            old.unlink()
    for name, text in drawn.items():
        (directory / name).write_text(text)
    print(f"{directory.relative_to(ICONS.parent.parent)}: {len(drawn)} icons")


def main():
    hicolor = parse(HERE / "hicolor.txt")
    win3x = dict(hicolor)
    for maps in sorted((HERE / "canoe-win3x").glob("*.txt")):
        family = parse(maps)
        if twice := win3x.keys() & family.keys():
            sys.exit(f"{maps.name}: drawn in another file too: {', '.join(sorted(twice))}")
        win3x |= family
    write(ICONS / "hicolor" / "scalable" / "actions", hicolor, small)
    write(ICONS / "canoe-win3x" / "16", win3x, small)
    write(ICONS / "canoe-win3x" / "32", win3x, large)


if __name__ == "__main__":
    main()
