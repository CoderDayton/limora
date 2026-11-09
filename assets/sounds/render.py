"""Render Limora's agent sounds with signalflow: done.wav and attention.wav.

Run with a Python that has signalflow installed:
    python render.py <output folder>
"""
import sys
import signalflow as sf

RATE = 44100
graph = sf.AudioGraph(output_device=sf.AudioOut_Dummy(2), start=False)


def note(freq, start, length, level, bright=0.0, attack=0.008):
    # A soft bell: the fundamental, a quiet octave and a faint fifth above.
    tone = (
        sf.SineOscillator(freq)
        + sf.SineOscillator(freq * 2) * (0.14 + bright)
        + sf.SineOscillator(freq * 3) * (0.03 + bright / 2)
    )
    env = sf.ASREnvelope(attack, 0.0, length, curve=3.0)
    return sf.OneTapDelay(tone * env * level, start, 2.0)


def room(dry, spread):
    # A Schroeder hall: four combs in parallel, then two allpasses to
    # diffuse them. `spread` shifts the delays so left and right differ.
    combs = sf.Sum(
        [
            sf.CombDelay(dry, delay * spread, 0.82, 0.2)
            for delay in (0.0297, 0.0371, 0.0411, 0.0437)
        ]
    )
    wet = sf.AllpassDelay(sf.AllpassDelay(combs * 0.25, 0.005 * spread, 0.7, 0.05), 0.0017 * spread, 0.7, 0.05)
    return sf.SVFilter(wet, "low_pass", 2600)


def render(notes, seconds, path):
    dry = sf.Sum(notes)
    left = sf.Tanh(dry * 0.85 + room(dry, 1.0) * 0.38)
    right = sf.Tanh(dry * 0.85 + room(dry, 1.13) * 0.38)
    stereo = sf.ChannelArray([left, right])
    buf = graph.render_subgraph_to_new_buffer(stereo, int(RATE * seconds))
    buf.save(path)


out = sys.argv[1]
# Finished: a settled rising fifth, E4 then B4, left to ring out.
render(
    [note(329.63, 0.0, 0.7, 0.5), note(493.88, 0.13, 1.1, 0.45)],
    2.4,
    f"{out}/done.wav",
)
# Needs you: one quick, slightly brighter strike on A4.
render([note(440.0, 0.0, 0.32, 0.6, bright=0.12, attack=0.003)], 1.6, f"{out}/attention.wav")
