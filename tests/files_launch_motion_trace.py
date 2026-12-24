#!/usr/bin/env python3
"""Validate actual private-Xvfb launch traces (not synthetic Apple frames).
Run against the log from window_scale_motion_capture.py, or any capture with
VEYRA_WINDOW_MOTION_TRACE=1 that cold-launches a single Files window.
Use --reduced for a reduced-motion session. Does not start external processes.
"""
import argparse
import re
from pathlib import Path


def main(args):
    text = args.log.read_text()
    assert 'client surface mapped' in text, 'no real client map in trace'
    frames = re.findall(
        r'window motion frame kind=first-map x=(-?\d+) y=(-?\d+) '
        r'w=(\d+) h=(\d+) alpha=([.\d]+) physical=(-?\d+),(-?\d+),(\d+)x(\d+)', text
    )
    if args.reduced:
        assert not frames, 'reduced motion must bypass reveal'
        print('PASS: reduced Files launch has no reveal frames')
        return
    assert len(frames) >= 2, 'expected multiple sampled reveal frames'
    assert text.count('window motion settled kind=first-map') == 1, 'expected one finite reveal'
    physical = [tuple(map(int, row[5:])) for row in frames]
    assert all(float(row[4]) == 1 for row in frames), 'reveal should not fade'
    for before, after in zip(physical, physical[1:]):
        assert after[2] >= before[2] and after[3] >= before[3], (before, after)
    cx, cy = physical[0][0]*2+physical[0][2], physical[0][1]*2+physical[0][3]
    for x,y,w,h in physical:
        assert abs(2*x+w-cx) <= 3 and abs(2*y+h-cy) <= 3, 'window center drifted'
    assert physical[-1][2] > physical[0][2], 'no change in painted physical width'
    print('PASS: centered no-fade reveal, physical poses:', physical)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('log', type=Path)
    parser.add_argument('--reduced', action='store_true')
    main(parser.parse_args())
