#!/usr/bin/env python3
"""Compare the frames of two stand runs, allowing for animation noise (LPT-2304). Needs only Pillow.

    compare-frames.py A1 A2 B1 B2 [--glob 'candidate-*.png']

A1 and A2 are two runs of the same stand and build (A = the reference, for example the posted-message stand), B1 and B2
two runs of the stand under test. Frames are matched by file name. Noise is every pixel (grown by 2 px) that differs
between the two runs of one side: spinners, clock text and other animation, which differ between any two runs. A frame
is *equal* when A1 and B1 differ nowhere outside that noise, *explained* never by hand: whatever is left over is
printed with its bounding box as UNEXPLAINED. Exit code 0 when no frame has unexplained pixels.
"""
import pathlib
import sys

from PIL import Image, ImageChops, ImageFilter


def mask(a, b):
    """255 where the two RGBA images differ in any channel."""
    d = ImageChops.difference(a, b)
    r, g, bch, al = d.split()
    m = ImageChops.lighter(ImageChops.lighter(r, g), ImageChops.lighter(bch, al))
    return m.point(lambda v: 255 if v else 0)


def count(m):
    return m.histogram()[255]


def main(argv):
    pattern = 'candidate-*.png'
    if '--glob' in argv:
        i = argv.index('--glob')
        pattern = argv[i + 1]
        del argv[i:i + 2]
    a1, a2, b1, b2 = (pathlib.Path(p) for p in argv[:4])
    names = sorted(p.name for p in a1.glob(pattern))
    bad = same = 0
    for name in names:
        imgs = [Image.open(d / name).convert('RGBA') for d in (a1, a2, b1, b2)]
        if len({i.size for i in imgs}) != 1:
            print(f'{name}: SIZE {[i.size for i in imgs]}')
            bad += 1
            continue
        noise = ImageChops.lighter(mask(imgs[0], imgs[1]), mask(imgs[2], imgs[3])).filter(ImageFilter.MaxFilter(5))
        cross = ImageChops.lighter(mask(imgs[0], imgs[2]), mask(imgs[1], imgs[3]))
        left = ImageChops.subtract(cross, noise)
        n_cross, n_left = count(cross), count(left)
        if n_left:
            bad += 1
            print(f'{name}: UNEXPLAINED {n_left} px of {n_cross} differing, bbox {left.getbbox()}')
        else:
            same += 1
            print(f'{name}: equal ({n_cross} px differ, all inside the animation noise)')
    print(f'{len(names)} frames: {same} equal, {bad} not equal')
    return 1 if bad else 0


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
