"""Test signals and measurements that share no code with hear."""

import array
import math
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
