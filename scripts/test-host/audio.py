"""Test signals and measurements that share no code with hear."""

import array
import math
import random
import wave

RATE = 48000


def write_tone(path, seconds, frequencies, lead=0.0, amplitude=0.4):
    """Writes a PCM16 WAV with one sine per channel after `lead` seconds."""
    samples = array.array("h")
    for frame in range(round(seconds * RATE)):
        for frequency in frequencies:
            time = frame / RATE - lead
            value = math.sin(math.tau * frequency * time) * amplitude if time >= 0 else 0
            samples.append(round(value * 32767))
    with wave.open(str(path), "wb") as out:
        out.setnchannels(len(frequencies))
        out.setsampwidth(2)
        out.setframerate(RATE)
        out.writeframes(samples.tobytes())


def read(path):
    """Returns one list of samples in [-1, 1] per channel."""
    with wave.open(str(path), "rb") as source:
        assert source.getsampwidth() == 2 and source.getframerate() == RATE
        channels = source.getnchannels()
        samples = array.array("h", source.readframes(source.getnframes()))
    return [[value / 32768 for value in samples[index::channels]] for index in range(channels)]


def samples(path):
    """The PCM16 samples of a file, interleaved."""
    with wave.open(str(path), "rb") as source:
        return array.array("h", source.readframes(source.getnframes()))


class Noise:
    """Noise in which any 16 samples tell their position, so a gap shows."""

    def __init__(self, path, seconds, loudest=8000, channels=2):
        """Writes a WAV file, or bare samples if the path ends in .pcm."""
        source = random.Random(7)
        self.channels = channels
        noise = array.array("h", (source.randint(-loudest, loudest) for _ in range(RATE * seconds * channels)))
        starts = range(0, len(noise) - 16, channels)
        self.where = {noise[at : at + 16].tobytes(): at // channels for at in starts}
        if path.suffix == ".pcm":
            path.write_bytes(noise.tobytes())
            return
        with wave.open(str(path), "wb") as out:
            out.setnchannels(channels)
            out.setsampwidth(2)
            out.setframerate(RATE)
            out.writeframes(noise.tobytes())

    def missing(self, recorded):
        """Frames of the noise that interleaved samples of it leave out between the
        first and the last found, also where they hold silence of the same length.
        None without any noise. A player may go through the noise again and again."""
        window, frames, at = 16 // self.channels, len(self.where), 0
        expected, missing = None, 0
        while (at + window) * self.channels <= len(recorded):
            found = self.where.get(recorded[at * self.channels : (at + window) * self.channels].tobytes())
            if found is None:
                at += 1
                continue
            gap = 0 if expected is None else (found - expected) % (frames + window)
            # A window across the end of a silence or of the noise is not found.
            missing += gap if gap > 2 * window else 0
            expected, at = found + window, at + window
        return None if expected is None else missing


def level(samples, frequency):
    """Amplitude of one frequency in dBFS (Hann window and Goertzel)."""
    count = len(samples)
    coefficient = 2 * math.cos(math.tau * frequency / RATE)
    one = two = 0.0
    for index, value in enumerate(samples):
        window = 0.5 - 0.5 * math.cos(math.tau * index / count)
        one, two = value * window + coefficient * one - two, one
    power = one * one + two * two - coefficient * one * two
    amplitude = 4 * math.sqrt(max(power, 0)) / count
    return 20 * math.log10(max(amplitude, 1e-9))


def onset(samples, threshold=0.05):
    """First frame whose magnitude reaches the threshold, or None."""
    return next((i for i, value in enumerate(samples) if abs(value) >= threshold), None)
