// The minute on the landing page: selecting, writing the commands and playing.
import { MINUTE, minute, parts, RATE, render, type App } from "./score";

const SEGMENT = 5;
const root = document.querySelector<HTMLElement>("[data-minute]")!;
const find = <T extends HTMLElement>(name: string) => root.querySelector<T>(`[data-${name}]`)!;
const chart = find("chart");
const segments = [...root.querySelectorAll<HTMLElement>("[data-segment]")];
const edges = {
  start: root.querySelector<HTMLInputElement>('[data-edge="start"]')!,
  end: root.querySelector<HTMLInputElement>('[data-edge="end"]')!
};
const play = find<HTMLButtonElement>("play");
const letters = [...document.querySelectorAll<HTMLElement>("[data-letter]")];
const calm = window.matchMedia("(prefers-reduced-motion: reduce)");

let start = 26.1;
let end = 27.9;
let app: App | "" = "";

const tenth = (time: number) => Math.round(time * 10) / 10;
const clock = (time: number) => `${Math.floor(time / 60)}:${(time % 60).toFixed(1).padStart(4, "0")}`;

/** A size as hear prints it, for a mono WAV file. */
function size(seconds: number) {
  const kib = (44 + Math.round(seconds * RATE) * 2) / 1024;
  return kib < 1024 ? `${kib.toFixed(1)} KiB` : `${(kib / 1024).toFixed(1)} MiB`;
}

function show() {
  segments.forEach((segment, index) => {
    const from = Math.max(0, start - index * SEGMENT) / SEGMENT;
    const to = Math.min(SEGMENT, end - index * SEGMENT) / SEGMENT;
    const mark = segment.querySelector<HTMLElement>("[data-mark]")!;
    mark.hidden = to <= from;
    mark.style.left = `${from * 100}%`;
    mark.style.width = `${(to - from) * 100}%`;
    mark.classList.toggle("is-start", start >= index * SEGMENT && start < (index + 1) * SEGMENT);
    mark.classList.toggle("is-end", end > index * SEGMENT && end <= (index + 1) * SEGMENT);
  });
  find("start").textContent = clock(start);
  find("end").textContent = clock(end);
  find("app").textContent = app ? ` --app ${app}` : "";
  find("size").textContent = `part.wav: ${(end - start).toFixed(3)} s, ${size(end - start)}`;
  chart.dataset.only = app;
  edges.start.value = String(start);
  edges.end.value = String(end);
  edges.start.setAttribute("aria-valuetext", clock(start));
  edges.end.setAttribute("aria-valuetext", clock(end));
}

function select(from: number, to: number) {
  stop();
  start = tenth(Math.max(0, Math.min(from, to, MINUTE - 0.1)));
  end = tenth(Math.min(MINUTE, Math.max(from, to, start + 0.1)));
  show();
}

/** The time under a point, on the row nearest to it. */
function timeAt(x: number, y: number) {
  let nearest = { distance: Infinity, time: 0 };
  segments.forEach((segment, index) => {
    const box = segment.getBoundingClientRect();
    const across = Math.max(box.left - x, 0, x - box.right);
    const down = Math.max(box.top - y, 0, y - box.bottom);
    const distance = down * 10_000 + across;
    if (distance >= nearest.distance) return;
    const share = Math.max(0, Math.min(1, (x - box.left) / box.width));
    nearest = { distance, time: (index + share) * SEGMENT };
  });
  return nearest.time;
}

let drag: { from: number; before: [number, number]; x: number; moved: boolean } | undefined;

chart.addEventListener("pointerdown", (event) => {
  if (event.button !== 0 || (event.target as Element).closest("button")) return;
  const time = timeAt(event.clientX, event.clientY);
  // Close to an edge, the drag moves that edge.
  const reach = (12 / segments[0].getBoundingClientRect().width) * SEGMENT;
  const from = Math.abs(time - start) < reach ? end : Math.abs(time - end) < reach ? start : time;
  drag = { from, before: [start, end], x: event.clientX, moved: false };
  chart.setPointerCapture(event.pointerId);
});

chart.addEventListener("pointermove", (event) => {
  if (!drag) return;
  drag.moved ||= Math.abs(event.clientX - drag.x) > 4;
  if (drag.moved) select(drag.from, timeAt(event.clientX, event.clientY));
});

chart.addEventListener("pointerup", (event) => {
  if (drag && !drag.moved) {
    const time = timeAt(event.clientX, event.clientY);
    const part = parts.find((known) => time >= known.start && time <= known.end);
    if (part) select(part.start, part.end);
    else select(time - 0.5, time + 0.5);
  }
  drag = undefined;
});

// The browser takes over a touch that scrolls the page.
chart.addEventListener("pointercancel", () => {
  if (drag) select(...drag.before);
  drag = undefined;
});

for (const button of root.querySelectorAll<HTMLButtonElement>("[data-part]")) {
  button.addEventListener("click", () => {
    const part = parts.find(({ name }) => name === button.dataset.part)!;
    select(part.start, part.end);
    begin();
  });
}

edges.start.addEventListener("input", () => {
  const next = Number(edges.start.value);
  select(next, Math.max(end, next + 0.1));
});
edges.end.addEventListener("input", () => {
  const next = Number(edges.end.value);
  select(Math.min(start, next - 0.1), next);
});

find("pens").addEventListener("change", (event) => {
  stop();
  app = (event.target as HTMLInputElement).value as App | "";
  show();
});

// Playing makes one second at a time, a little ahead of the ear.
let context: AudioContext | undefined;
let playing: { stop: () => void } | undefined;

function begin() {
  stop();
  context ??= new AudioContext({ sampleRate: RATE });
  const audio = context;
  void audio.resume();
  const sound = app ? minute.filter((one) => one.app === app) : minute;
  const [from, until] = [start, end];
  const begun = audio.currentTime + 0.08;
  const output = audio.createGain();
  output.gain.value = 0.7;
  output.connect(audio.destination);
  const levels: number[] = [];
  let made = 0;
  let frame = 0;

  const tick = () => {
    const now = audio.currentTime - begun;
    while (made < until - from && made < now + 1.5) {
      const seconds = Math.min(1, until - from - made);
      const samples = render(sound, from + made, seconds);
      const buffer = audio.createBuffer(1, samples.length, RATE);
      buffer.copyToChannel(samples, 0);
      const source = audio.createBufferSource();
      source.buffer = buffer;
      source.connect(output);
      source.start(begun + made);
      for (let first = 0; first < samples.length; first += RATE / 50) {
        let peak = 0;
        for (const sample of samples.subarray(first, first + RATE / 50)) peak = Math.max(peak, Math.abs(sample));
        levels.push(peak);
      }
      made += seconds;
    }
    if (now >= until - from) return stop();
    const time = from + Math.max(0, now);
    segments.forEach((segment, index) => {
      const head = segment.querySelector<HTMLElement>("[data-head]")!;
      const here = time >= index * SEGMENT && time < (index + 1) * SEGMENT;
      head.style.opacity = here ? "1" : "0";
      if (here) head.style.left = `${((time - index * SEGMENT) / SEGMENT) * 100}%`;
    });
    if (!calm.matches) {
      // The sound runs through the word, a letter at a time.
      letters.forEach((letter, index) => {
        const step = Math.floor((now - index * 0.045) * 50);
        const level = Math.max(levels[step] ?? 0, 0.75 * (levels[step - 2] ?? 0), 0.5 * (levels[step - 4] ?? 0));
        letter.style.fontStretch = `${Math.min(124, 58 + 120 * level)}%`;
      });
    }
    frame = requestAnimationFrame(tick);
  };

  play.classList.add("is-playing");
  find("play-label").textContent = "Stop";
  playing = {
    stop: () => {
      cancelAnimationFrame(frame);
      output.gain.setTargetAtTime(0, audio.currentTime, 0.01);
      setTimeout(() => output.disconnect(), 80);
      for (const letter of letters) letter.style.fontStretch = "";
      for (const head of root.querySelectorAll<HTMLElement>("[data-head]")) head.style.opacity = "0";
      play.classList.remove("is-playing");
      find("play-label").textContent = "Play part";
    }
  };
  tick();
}

function stop() {
  const current = playing;
  playing = undefined;
  current?.stop();
}

play.addEventListener("click", () => (playing ? stop() : begin()));
play.hidden = false;
find("edges").hidden = false;
show();
