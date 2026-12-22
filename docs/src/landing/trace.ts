// Draws sound as a pen on chart paper would, and measures it the way hear does.
import { RATE } from "./score";

/**
 * An SVG path of the lowest and highest sample in each step, one unit wide per
 * step and `height` units for full scale. Silence is one straight line, or left
 * out with `rest` as "m", where several pens share a line.
 */
export function trace(samples: Float32Array, steps: number, height: number, rest: "h" | "m" = "h"): string {
  const silence = (length: number) => (rest === "h" ? `h${length}` : `m${length} 0`);
  const size = samples.length / steps;
  let path = "M0 0";
  let level = 0;
  let still = 0;
  const pen = (next: number, across: 0 | 1) => {
    path += across ? `l1 ${next - level}` : `v${next - level}`;
    level = next;
  };
  for (let step = 0; step < steps; step += 1) {
    let low = 0;
    let high = 0;
    for (let index = Math.floor(step * size); index < Math.floor((step + 1) * size); index += 1) {
      low = Math.min(low, samples[index]);
      high = Math.max(high, samples[index]);
    }
    const top = -Math.round(high * height);
    const bottom = -Math.round(low * height);
    if (top === 0 && bottom === 0 && level === 0) {
      still += 1;
      continue;
    }
    if (still > 0) path += silence(still);
    still = 0;
    pen(step % 2 ? bottom : top, 1);
    pen(step % 2 ? top : bottom, 0);
  }
  if (still > 0) path += silence(still);
  return path;
}

const STEP = RATE / 50;
const decibels = (level: number) => 20 * Math.log10(level);

export interface Measured {
  /** Where sound begins and becomes quiet for good, in seconds. */
  soundAt: number;
  quietAt: number;
  /** Where three samples in a row are at full scale. */
  clippingAt: number | null;
  peak: number;
  seconds: number;
}

/** Sound, quiet and clipping as the command reference defines them. */
export function measure(samples: Float32Array): Measured {
  const levels: number[] = [];
  for (let from = 0; from + STEP <= samples.length; from += STEP) {
    let sum = 0;
    for (let index = from; index < from + STEP; index += 1) sum += samples[index] ** 2;
    levels.push(decibels(Math.sqrt(sum / STEP)));
  }
  const first = levels.findIndex((level, index) => level > -50 && levels[index + 1] > -50);
  const last = levels.findLastIndex((level) => level > -55);
  let peak = 0;
  let full = 0;
  let clippingAt: number | null = null;
  samples.forEach((sample, index) => {
    peak = Math.max(peak, Math.abs(sample));
    full = Math.abs(sample) >= 1 ? full + 1 : 0;
    if (full === 3 && clippingAt === null) clippingAt = (index - 2) / RATE;
  });
  return {
    soundAt: (first * STEP) / RATE,
    quietAt: ((last + 1) * STEP) / RATE,
    clippingAt,
    peak: decibels(peak),
    seconds: samples.length / RATE
  };
}
