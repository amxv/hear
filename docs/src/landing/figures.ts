// The drawings of the landing page, made at build time from its own sounds and
// measured by the rules of the command reference.
import { apps, minute, MINUTE, render, sounds, type App, type Sound } from "./score";
import { measure, trace } from "./trace";

const SEGMENT = 5;
/** Units for full scale in a view box from -50 to 50. */
export const HEIGHT = 50;
export const STEPS = 480;

/** The minute in parts of five seconds, one pen per application. */
export const segments = Array.from({ length: MINUTE / SEGMENT }, (_, index) => ({
  start: index * SEGMENT,
  pens: apps
    .map((app) => ({
      app,
      path: trace(render(minute.filter((sound) => sound.app === app), index * SEGMENT, SEGMENT), STEPS, HEIGHT, "m")
    }))
    .filter(({ path }) => /[lv]/.test(path))
}));

type Unplaced = Omit<Sound, "at">;
const at = (seconds: number, sound: Unplaced): Sound => ({ ...sound, at: seconds });

function figure(app: App, list: Sound[], seconds: number, steps = 960) {
  const samples = render(list, 0, seconds);
  const measured = measure(samples);
  return { app, path: trace(samples, steps, HEIGHT), ...measured, share: (time: number) => `${(100 * time) / seconds}%` };
}

export const waiting = figure("MyGame", [at(2.4, sounds.jump()), at(3.1, sounds.coin()), at(3.5, sounds.coin()), at(4.2, sounds.jump())], 5);

export const following = figure(
  "MyGame",
  [at(1.2, sounds.coin()), at(1.7, sounds.jump()), at(2.7, sounds.coin()), at(3.05, sounds.coin()), at(3.4, sounds.coin())],
  7
);

export const lastMinute = figure("Music", minute.filter(({ app }) => app === "Music"), MINUTE, 1200);

export const clipped = figure("MyGame", [at(0.25, sounds.explosion())], 3);

export const several = figure("Meeting", minute.filter(({ app }) => app === "Meeting").map((sound) => ({ ...sound, at: sound.at - 21.2 })), 16);

/** Starts on `ready`, which the drawing puts at 1 second. */
export const triggered = figure("MyGame", [at(1.05, sounds.coin()), at(1.6, sounds.coin()), at(2.2, sounds.explosion(1.6))], 5);
