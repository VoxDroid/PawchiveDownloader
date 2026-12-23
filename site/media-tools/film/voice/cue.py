"""Speak one film cue in one language. Usage: cue.py LANG CUE VOICE OUT [speed]"""
import sys

import soundfile as sf

from narrate import SR, Speaker, words

lang, cue, voice, out = sys.argv[1:5]
speed = float(sys.argv[5]) if len(sys.argv) > 5 else 1.0
text = words(lang)[cue]
a = Speaker(lang, voice).speak(text, speed)
sf.write(out, a, SR)
print(out, round(len(a) / SR, 2), '|', text)
