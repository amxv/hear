import { existsSync, linkSync, mkdtempSync, rmSync, statSync } from "node:fs"
import { dirname, extname, join, resolve } from "node:path"

export function seconds(value: string): number {
  if (!/^(?:\d+:){0,2}\d+(?:\.\d+)?$/.test(value))
    throw Error("Expected seconds or a timestamp like 1:23.5")
  const parts = value.split(":").map(Number)
  if (parts.slice(1).some(n => n >= 60)) throw Error("Invalid timestamp " + value)
  const n = parts.reduce((sum, part) => sum * 60 + part)
  if (!Number.isFinite(n)) throw Error("Timestamp too large")
  return n
}

export function size(bytes: number) {
  let n = bytes, unit = 0
  const units = ["B", "KiB", "MiB", "GiB", "TiB"]
  while (n >= 1024 && unit < units.length - 1) {
    n /= 1024
    unit++
  }
  return n.toFixed(unit ? 1 : 0) + " " + units[unit]
}

function run(args: string[]) {
  const p = Bun.spawnSync(args, { stderr: "pipe", stdout: "pipe" })
  if (!p.success) throw Error(p.stderr.toString().trim() || args[0] + " failed")
  return p.stdout.toString()
}

export function inspect(file: string) {
  const path = resolve(file)
  const stats = statSync(path)
  if (!stats.isFile()) throw Error("Expected a regular file")
  const { streams, format } = JSON.parse(run([
    "ffprobe", "-v", "error", "-select_streams", "a:0",
    "-show_entries", "stream=codec_name,channels,sample_rate,duration:format=duration:format_tags=title,artist,album,album_artist",
    "-of", "json", path,
  ]))
  if (!streams.length) throw Error("No audio stream in " + path)
  const s = streams[0]
  return {
    path, bytes: stats.size, size: size(stats.size),
    seconds: Number(s.duration ?? format.duration) || null,
    codec: s.codec_name, channels: s.channels, sampleRate: Number(s.sample_rate),
    tags: format.tags ?? {},
  }
}

const codecs = {
  wav: "pcm_s16le", mp3: "libmp3lame", m4a: "aac", aac: "aac",
  flac: "flac", ogg: "libvorbis", opus: "libopus", webm: "libopus", aiff: "pcm_s16be",
}

export const formats = Object.keys(codecs).join(", ")

export async function output(file: string, source: (dir: string) => Promise<string[]>) {
  const path = resolve(file)
  const ext = extname(path).slice(1).toLowerCase()
  if (!Object.hasOwn(codecs, ext)) throw Error("Choose an output extension from " + formats)
  if (existsSync(path)) throw Error("File already exists: " + path)
  const dir = mkdtempSync(join(dirname(path), ".hear-"))
  try {
    const tmp = join(dir, "audio." + ext)
    const input = await source(dir)
    run(["ffmpeg", "-nostdin", "-v", "error", "-xerror", "-abort_on", "empty_output",
      ...input, "-map", "0:a:0", "-c:a", codecs[ext as keyof typeof codecs],
      ...(["m4a", "mp3", "aac"].includes(ext) ? ["-b:a", "192k"] : []), tmp])
    const info = inspect(tmp)
    linkSync(tmp, path)
    return { ...info, path }
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
}

export async function edit(input: string, out: string, start = 0, end?: number) {
  if (end !== undefined && end <= start) throw Error("End must be after start")
  const path = resolve(input)
  if (!statSync(path).isFile()) throw Error("Expected a regular file")
  return output(out, async () => [
    "-ss", String(start), "-i", path,
    ...(end !== undefined ? ["-t", String(end - start)] : []),
  ])
}
