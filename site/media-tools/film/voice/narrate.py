"""Narrates the film in one language and mixes it over its music.

Uses Kokoro v1.0 (Apache-2.0) through kokoro-onnx, run locally. Get the model
files from the kokoro-onnx releases and point KOKORO_DIR at them:

  pip install kokoro-onnx==0.6.1 "misaki[ja,zh]" soundfile numpy
  KOKORO_DIR=~/kokoro python3 site/media-tools/film/voice/narrate.py en af_heart

The words are each language's film.cues in site/content/<lang>.json. With
--text FILE they come from one file instead, {"<lang>": {"cues": {...}}}.
The voices used are listed in site/media/film/voice.json.
"""
import argparse
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

import numpy as np
import soundfile as sf
from kokoro_onnx import Kokoro

ROOT = Path(__file__).resolve().parents[4]
FILM = ROOT / 'site/media/film'
SR = 24000
CODES = {'en': 'en-us', 'es': 'es', 'fr': 'fr-fr', 'pt_BR': 'pt-br'}
# Counts the Japanese reader would get wrong.
SAY = {'4 つ': 'よっつ', '6 つ': 'むっつ', '9 つ': 'ここのつ'}
LATIN = re.compile(r'[A-Za-z][A-Za-z0-9-]*(?:\s+[A-Za-z][A-Za-z0-9-]*)*')
MARKS = {'、': ',', '，': ',', '。': '.', '：': ':', '；': ';', '！': '!', '？': '?'}


def words(lang, text_file=None):
    """The film's captions in one language, by cue."""
    if text_file:
        return json.loads(Path(text_file).read_text(encoding='utf-8'))[lang]['cues']
    return json.loads((ROOT / f'site/content/{lang}.json').read_text(encoding='utf-8'))['film']['cues']


class Speaker:
    def __init__(self, lang, voice):
        models = Path(os.environ.get('KOKORO_DIR', '.')).expanduser()
        self.kokoro = Kokoro(str(models / 'kokoro-v1.0.onnx'), str(models / 'voices-v1.0.bin'))
        self.lang, self.voice = lang, voice
        self.g2p = None
        if lang == 'ja':
            from misaki import ja
            self.g2p = ja.JAG2P()
        elif lang == 'zh_CN':
            from misaki import zh
            self.g2p = zh.ZHG2P()

    def phonemes(self, text):
        """Japanese and Chinese, with the English names in them read as English."""
        if self.lang == 'ja':
            for a, b in SAY.items():
                text = text.replace(a, b)
        r = self.g2p(text)
        ph = r[0] if isinstance(r, tuple) else r
        for w in LATIN.findall(text):
            pat = r'\s*-\s*'.join(r'\s+'.join(map(re.escape, part.split())) for part in w.split('-'))
            en = self.kokoro.tokenizer.phonemize(w, 'en-us')
            ph, n = re.subn(pat, ' ' + en + ' ', ph)
            assert n >= 1, (w, ph)
        for a, b in MARKS.items():
            ph = ph.replace(a, b + ' ')
        ph = re.sub(r' +', ' ', ph).strip()
        bad = sorted(set(c for c in ph if c not in self.kokoro.tokenizer.vocab))
        assert not bad, (bad, ph)
        return ph

    def speak(self, text, speed=1.0):
        """The spoken line, without the silence around it."""
        if self.g2p:
            a, sr = self.kokoro.create(self.phonemes(text), voice=self.voice, speed=speed, is_phonemes=True)
        else:
            a, sr = self.kokoro.create(text, voice=self.voice, speed=speed, lang=CODES[self.lang])
        assert sr == SR
        a = np.asarray(a, dtype=np.float32)
        idx = np.where(np.abs(a) > 0.01)[0]
        if len(idx) == 0:
            return a
        pad = int(0.03 * sr)
        return a[max(0, idx[0] - pad):min(len(a), idx[-1] + pad)]


def main():
    p = argparse.ArgumentParser()
    p.add_argument('lang')
    p.add_argument('voice')
    p.add_argument('--text', help='a file with the words, instead of site/content')
    args = p.parse_args()
    meta = json.loads((FILM / 'film.json').read_text())
    length, cues = meta['length'], meta['cues']
    texts = words(args.lang, args.text)
    speaker = Speaker(args.lang, args.voice)
    work = Path(tempfile.mkdtemp(prefix='film-voice-'))

    track = np.zeros(int(length * SR) + SR, dtype=np.float32)
    report = []
    for i, c in enumerate(cues):
        limit = (cues[i + 1]['start'] if i + 1 < len(cues) else length) - 0.3
        at = c['start'] + 0.25
        avail = limit - at
        # A line that would run into the next one is read a little faster.
        for speed in (1.0, 1.05, 1.10, 1.15, 1.20, 1.25):
            a = speaker.speak(texts[c['id']], speed)
            dur = len(a) / SR
            if dur <= avail:
                break
        start = int(at * SR)
        track[start:start + len(a)] += a[:len(track) - start]
        report.append(dict(id=c['id'], speed=speed, dur=round(dur, 2), avail=round(avail, 2),
                           fits=bool(dur <= avail), over=round(max(0, dur - avail), 2)))
    vo = work / f'{args.lang}-track.wav'
    sf.write(vo, track[:int(length * SR)], SR)
    out = FILM / f'film-{args.lang}.mp4'
    filt = ';'.join([
        f'[1:a]aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,apad,atrim=0:{length},asplit=2[vo][sc]',
        f'[0:a]aformat=sample_fmts=fltp:channel_layouts=stereo,apad,atrim=0:{length}[bed]',
        '[bed][sc]sidechaincompress=threshold=0.02:ratio=8:attack=20:release=400[duck]',
        '[duck][vo]amix=inputs=2:normalize=0:weights=1 1.6,loudnorm=I=-16:TP=-1.5,aresample=48000[a]'])
    subprocess.run(['ffmpeg', '-y', '-loglevel', 'error', '-i', str(FILM / 'film.mp4'), '-i', str(vo),
                    '-filter_complex', filt, '-map', '0:v', '-map', '[a]', '-c:v', 'copy',
                    '-c:a', 'aac', '-b:a', '128k', '-ar', '48000', '-t', str(length),
                    '-movflags', '+faststart', str(out)], check=True)
    vo.unlink()
    work.rmdir()
    print(json.dumps(dict(lang=args.lang, out=str(out), cues=report)))


if __name__ == '__main__':
    main()
