"""Puts the film together: the recorded parts, the music cut to length, a
click for every click, a few other sounds, and the chapter times.

  python3 site/media-tools/film/assemble.py WORK_DIR

WORK_DIR holds footage/ (the .mkv parts and beats.json from footage.mjs) and
audio/ (from audio/). Writes site/media/film/film.mp4, poster.webp and
film.json; the site's build turns film.json and each language's film.cues
into captions.
"""
import json
import subprocess
import sys
import wave
from pathlib import Path

import numpy as np

WORK = Path(sys.argv[1]).resolve()
OUT = Path(__file__).resolve().parents[2] / 'media' / 'film'
OUT.mkdir(parents=True, exist_ok=True)
W, H = 1440, 810
RATE = 48000
# The music: 96 BPM in 4/4, first downbeat of the body at 4 s, one bar 2.5 s,
# and its last chord 4 s before the end.
BAR = 2.5

shot = json.loads((WORK / 'footage' / 'beats.json').read_text())
fps = shot['fps']
length = shot['frames'] / fps
assert abs((length - 8) / BAR - round((length - 8) / BAR)) < 1e-6, f'{length} s is off the bar grid'
parts = {p['id']: p for p in shot['segments']}
start = {k: p['start'] / fps for k, p in parts.items()}

# --------------------------------------------------------------- video
listing = WORK / 'parts.txt'
listing.write_text(''.join(
    f"file '{(WORK / 'footage' / p['file']).as_posix()}'\n" for p in shot['segments']))
subprocess.run(
    ['ffmpeg', '-y', '-loglevel', 'error', '-f', 'concat', '-safe', '0', '-i', str(listing),
     '-vf', f'scale={W}:{H}:flags=lanczos+accurate_rnd+full_chroma_int,format=yuv420p,setsar=1',
     '-r', str(fps), '-c:v', 'libx264', '-preset', 'veryslow', '-crf', '26', '-tune', 'animation',
     '-g', str(fps * 3),
     '-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709',
     '-an', str(WORK / 'video.mp4')],
    check=True)

# --------------------------------------------------------------- audio


def load(name):
    raw = subprocess.check_output(
        ['ffmpeg', '-v', 'error', '-i', str(WORK / 'audio' / name),
         '-f', 'f32le', '-ac', '2', '-ar', str(RATE), '-'])
    return np.frombuffer(raw, dtype=np.float32).reshape(-1, 2).copy()


n = int(round(length * RATE))
mix = np.zeros((n, 2), dtype=np.float32)


def put(sound, at, gain=1.0):
    i = int(round(at * RATE))
    if i >= n:
        return
    j = min(n, i + len(sound))
    mix[i:j] += sound[: j - i] * gain


music = load('music.wav')
cut = length - 5.0          # where the ending crossfades in, on the bar grid
fade = int(1.0 * RATE)
a = music[: int((cut + 1.0) * RATE)].copy()
a[-fade:] *= np.linspace(1, 0, fade, dtype=np.float32)[:, None]
b = music[int(103.0 * RATE): int(108.0 * RATE)].copy()
b[:fade] *= np.linspace(0, 1, fade, dtype=np.float32)[:, None]
put(a, 0)
put(b, cut)

click, pop, whoosh, done = (load(f) for f in ('click.wav', 'pop.wav', 'whoosh.wav', 'done.wav'))
for c in shot['clicks']:
    put(click, c / fps, 0.9)
# What footage.mjs marked: the sound, how late it starts and how loud it is.
EFFECTS = {
    'land': (pop, 0.0, 1.0),       # the paw comes down
    'word': (pop, 0.05, 0.55),     # a word beside the small window
    'added': (done, 0.05, 0.8),    # the posts are in the queue
    'wipe': (whoosh, 0.18, 0.9),   # the orange block crosses
    'grow': (whoosh, 0.1, 0.7),    # the window fills the picture
}
for s in shot['sounds']:
    if s['name'] in EFFECTS:
        sound, late, gain = EFFECTS[s['name']]
        put(sound, s['at'] / fps + late, gain)

peak = float(np.abs(mix).max())
if peak > 0.89:
    mix *= 0.89 / peak
pcm = (np.clip(mix, -1, 1) * 32767).astype('<i2')
with wave.open(str(WORK / 'mix.wav'), 'wb') as w:
    w.setnchannels(2)
    w.setsampwidth(2)
    w.setframerate(RATE)
    w.writeframes(pcm.tobytes())

subprocess.run(
    ['ffmpeg', '-y', '-loglevel', 'error', '-i', str(WORK / 'video.mp4'), '-i', str(WORK / 'mix.wav'),
     '-map', '0:v', '-map', '1:a', '-c:v', 'copy', '-c:a', 'aac', '-b:a', '128k',
     '-t', f'{length}', '-movflags', '+faststart', str(OUT / 'film.mp4')],
    check=True)

# --------------------------------------------------------------- poster
poster = next(s['at'] for s in shot['sounds'] if s['name'] == 'poster')
subprocess.run(
    ['ffmpeg', '-y', '-loglevel', 'error', '-ss', f'{poster / fps:.3f}',
     '-i', str(OUT / 'film.mp4'), '-frames:v', '1', '-c:v', 'libwebp', '-quality', '88',
     str(OUT / 'poster.webp')],
    check=True)

# --------------------------------------------------------------- times
order = ['paste', 'pick', 'download', 'layouts', 'links', 'library', 'watch', 'looks']
starts = [round(start[k], 2) for k in order]
cues = []
for i, k in enumerate(order):
    end = starts[i + 1] - 0.15 if i + 1 < len(order) else start['outro'] - 0.1
    cues.append({'id': k, 'start': starts[i], 'end': round(end, 2)})
cues.append({'id': 'outro', 'start': round(start['outro'] + 1.0, 2), 'end': round(length - 0.05, 2)})
info = {'length': round(length, 3), 'chapters': [int(s) for s in starts], 'cues': cues}
(OUT / 'film.json').write_text(json.dumps(info, indent=1) + '\n', newline='\n')
print(json.dumps(info))
