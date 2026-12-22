// The sound of the landing page: one made-up minute on a computer with four
// applications. The build draws it, and the browser plays the same samples.
// Every sample follows from its position alone, so any part can be made by itself.

export const RATE = 48_000;
export const MINUTE = 60;

export const apps = ["Music", "Meeting", "MyGame", "Mail"] as const;
export type App = (typeof apps)[number];

export interface Sound {
  app: App;
  at: number;
  seconds: number;
  /** The sample at `t` seconds into the sound. */
  wave: (t: number) => number;
}

const TAU = Math.PI * 2;
const sine = (hz: number, t: number) => Math.sin(TAU * hz * t);
const attack = (t: number, seconds: number) => (t < seconds ? t / seconds : 1);
const release = (t: number, length: number, seconds: number) =>
  t > length - seconds ? Math.max(0, (length - t) / seconds) : 1;
const note = (steps: number) => 220 * 2 ** (steps / 12);

/** A number from 0 to 1 that looks random and is the same for the same `n`. */
function chance(n: number) {
  let x = Math.imul(n ^ (n >>> 15), 0x2c1b3c6d);
  x = Math.imul(x ^ (x >>> 12), 0x297a2d39);
  return ((x ^ (x >>> 15)) >>> 0) / 0x1_0000_0000;
}

export const sounds = {
  kick: (): Omit<Sound, "at"> => ({
    app: "Music",
    seconds: 0.5,
    wave: (t) => 0.5 * Math.sin(TAU * (48 * t + 2.6 * (1 - Math.exp(-28 * t)))) * Math.exp(-9 * t) * release(t, 0.5, 0.05)
  }),
  pluck: (steps: number, level = 0.17): Omit<Sound, "at"> => ({
    app: "Music",
    seconds: 0.9,
    wave: (t) => {
      const hz = note(steps);
      const body = sine(hz, t) + 0.5 * sine(2 * hz, t) * Math.exp(-6 * t) + 0.3 * sine(3 * hz, t) * Math.exp(-11 * t);
      return level * body * attack(t, 0.004) * Math.exp(-4.6 * t) * release(t, 0.9, 0.1);
    }
  }),
  bass: (steps: number, seconds: number): Omit<Sound, "at"> => ({
    app: "Music",
    seconds,
    wave: (t) => {
      const hz = note(steps - 24);
      return 0.16 * (sine(hz, t) + 0.35 * sine(2 * hz, t)) * attack(t, 0.02) * Math.exp(-0.8 * t) * release(t, seconds, 0.08);
    }
  }),
  bell: (hz: number, seconds = 1.6): Omit<Sound, "at"> => ({
    app: "Mail",
    seconds,
    wave: (t) =>
      0.4 * (sine(hz, t) + 0.4 * sine(hz * 2.76, t) * Math.exp(-7 * t)) * attack(t, 0.003) * Math.exp(-3.4 * t) * release(t, seconds, 0.2)
  }),
  coin: (): Omit<Sound, "at"> => ({
    app: "MyGame",
    seconds: 0.55,
    wave: (t) => {
      const hz = t < 0.075 ? 988 : 1319;
      const square = sine(hz, t) + sine(3 * hz, t) / 3 + sine(5 * hz, t) / 5;
      return 0.36 * square * attack(t, 0.002) * Math.exp(-6 * Math.max(0, t - 0.075)) * release(t, 0.55, 0.08);
    }
  }),
  jump: (): Omit<Sound, "at"> => ({
    app: "MyGame",
    seconds: 0.34,
    wave: (t) => 0.42 * Math.sin(TAU * (190 * t + 900 * t * t)) * attack(t, 0.006) * release(t, 0.34, 0.26)
  }),
  /** Louder than full scale at first, so it clips. */
  explosion: (seconds = 2.6): Omit<Sound, "at"> => ({
    app: "MyGame",
    seconds,
    wave: (t) => {
      // Noise held for a while and joined by lines, which leaves its low part.
      const position = t * 1900;
      const from = Math.floor(position);
      const low = chance(from) + (chance(from + 1) - chance(from)) * (position - from) - 0.5;
      const rumble = sine(44 - 7 * t, t) * 0.7;
      return (3.3 * low + rumble) * attack(t, 0.004) * Math.exp(-1.9 * t) * release(t, seconds, 0.5);
    }
  }),
  syllable: (seed: number, seconds: number, pitch: number): Omit<Sound, "at"> => {
    const formant = 380 + 520 * chance(seed);
    const second = 1100 + 1100 * chance(seed + 77);
    const harmonics = Array.from({ length: 16 }, (_, index) => {
      const hz = pitch * (index + 1);
      const level =
        Math.exp(-(((hz - formant) / 210) ** 2)) + 0.45 * Math.exp(-(((hz - second) / 320) ** 2)) + (index === 0 ? 0.35 : 0);
      return { times: index + 1, level };
    });
    const loudness = 0.12 + 0.11 * chance(seed + 5);
    return {
      app: "Meeting",
      seconds,
      wave: (t) => {
        const phase = pitch * (t - 0.06 * t * t);
        let sum = 0;
        for (const { times, level } of harmonics) sum += level * Math.sin(TAU * times * phase);
        return loudness * sum * Math.sin((Math.PI * t) / seconds) ** 0.7;
      }
    };
  }
};

const place = (at: number, sound: Omit<Sound, "at">): Sound => ({ ...sound, at });

function music(from: number, bars: number, full: boolean): Sound[] {
  const beat = 0.6;
  const roots = [0, -4, 3, -2];
  const shape = [0, 7, 12, 16, 19, 16, 12, 7];
  const played: Sound[] = [];
  for (let bar = 0; bar < bars; bar += 1) {
    const start = from + bar * beat * 4;
    const root = roots[bar % roots.length];
    played.push(place(start, sounds.bass(root, beat * 4)));
    for (let half = 0; half < 8; half += 1) {
      played.push(place(start + (half * beat) / 2, sounds.pluck(root + shape[half], full ? 0.15 : 0.19)));
      if (full && half % 2 === 1) played.push(place(start + (half * beat) / 2, sounds.pluck(root + 24, 0.06)));
    }
    if (bar > 0 || full) {
      for (let count = 0; count < 4; count += 1) played.push(place(start + count * beat, sounds.kick()));
    }
  }
  return played;
}

function speech(from: number, until: number, seed: number): Sound[] {
  const said: Sound[] = [];
  let at = from;
  let index = seed;
  let pitch = 118;
  while (at < until) {
    const words = 5 + Math.floor(chance(index + 3) * 8);
    for (let word = 0; word < words && at < until; word += 1) {
      const seconds = 0.11 + 0.17 * chance(index);
      said.push(place(at, sounds.syllable(index, seconds, pitch * (1.06 - 0.012 * word))));
      at += seconds * (0.86 + 0.3 * chance(index + 9));
      index += 1;
    }
    at += 0.35 + 0.6 * chance(index + 21);
    pitch = pitch === 118 ? 187 : 118;
  }
  return said;
}

export const minute: Sound[] = [
  ...music(0.4, 8, false),
  place(8.3, sounds.bell(880)),
  place(8.48, sounds.bell(1318.5)),
  ...speech(21.6, 36.4, 40),
  place(24.1, sounds.jump()),
  place(26.2, sounds.coin()),
  place(26.75, sounds.coin()),
  place(27.3, sounds.coin()),
  place(31.4, sounds.jump()),
  place(33.9, sounds.bell(880)),
  place(34.08, sounds.bell(1318.5)),
  place(37.6, sounds.jump()),
  place(38.5, sounds.jump()),
  place(39.4, sounds.explosion(3.2)),
  ...music(43.6, 7, true),
  place(50.2, sounds.coin()),
  place(50.7, sounds.coin())
];

/** The named parts of the minute that the page offers to select. */
export const parts = [
  { name: "mail", app: "Mail", start: 8.3, end: 10.1 },
  { name: "a voice", app: "Meeting", start: 21.5, end: 24 },
  { name: "three coins", app: "MyGame", start: 26.1, end: 27.9 },
  { name: "explosion", app: "MyGame", start: 39.3, end: 42.6 }
] as const;

/** The sum of some sounds, limited to full scale as an output does. */
export function render(sound: Sound[], from: number, seconds: number, rate = RATE): Float32Array<ArrayBuffer> {
  const samples = new Float32Array(Math.round(seconds * rate));
  for (const { at, seconds: length, wave } of sound) {
    const first = Math.max(0, Math.ceil((at - from) * rate));
    const last = Math.min(samples.length, Math.floor((at + length - from) * rate));
    for (let index = first; index < last; index += 1) samples[index] += wave(index / rate + from - at);
  }
  for (let index = 0; index < samples.length; index += 1) samples[index] = Math.max(-1, Math.min(1, samples[index]));
  return samples;
}
