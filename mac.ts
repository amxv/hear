import { spawn } from "node:child_process"
import { once } from "node:events"
import { openSync, closeSync, writeSync } from "node:fs"
import { join } from "node:path"
import { output } from "./audio"

const query = `
function run() {
  const s = Application("Spotify")
  if (!s.running()) return JSON.stringify({state: "closed"})
  const state = s.playerState()
  if (state === "stopped") return JSON.stringify({state})
  const t = s.currentTrack
  const uri = t.spotifyUrl()
  return JSON.stringify({
    state, title: t.name(), artist: t.artist(), album: t.album(),
    albumArtist: t.albumArtist(), track: t.trackNumber(), disc: t.discNumber(),
    position: s.playerPosition(), duration: t.duration() / 1000,
    uri, artwork: t.artworkUrl(),
    url: uri && uri.startsWith("spotify:track:") ?
      "https://open.spotify.com/track/" + uri.split(":")[2] : undefined
  })
}`

export async function spotify() {
  try {
    const p = Bun.spawn(["/usr/bin/osascript", "-l", "JavaScript", "-e", query],
      { stdout: "pipe", stderr: "pipe", timeout: 5000 })
    const [out, err, code] = await Promise.all([
      new Response(p.stdout).text(), new Response(p.stderr).text(), p.exited,
    ])
    if (code || !out) throw Error(err.trim() || "Spotify did not respond")
    return JSON.parse(out)
  } catch (error) {
    return { state: "unavailable", error: String(error) }
  }
}

const rate = 48000

export function defaultExtension(duration: number) {
  // Leave room for the WAV header within the native listener's 50 MiB limit.
  return duration * rate * 2 + 4096 <= 50 * 1024 ** 2 ? ".wav" : ".mp3"
}

async function record(path: string, duration: number) {
  const fd = openSync(path, "wx", 0o600)
  const child = spawn(join(import.meta.dir, "node_modules/audiotee/bin/audiotee"),
    ["--sample-rate", String(rate), "--chunk-duration", "0.05"], { stdio: ["ignore", "pipe", "pipe"] })
  let logs = ""
  child.stderr.on("data", chunk => { logs = (logs + chunk).slice(-2048) })
  const done = once(child, "close").catch(e => { logs = String(e) })
  const stop = () => { child.kill("SIGTERM") }
  process.once("SIGINT", stop)
  process.once("SIGTERM", stop)
  const timer = setTimeout(stop, duration * 1000 + 10000)
  let left = Math.round(duration * rate) * 2
  let audible = false
  try {
    for await (const data of child.stdout) {
      const part = data.subarray(0, left)
      audible ||= part.some((byte: number) => byte !== 0)
      let offset = 0
      while (offset < part.length) offset += writeSync(fd, part, offset, part.length - offset)
      left -= part.length
      if (!left) break
    }
  } finally {
    clearTimeout(timer)
    closeSync(fd)
    stop()
    const force = setTimeout(() => child.kill("SIGKILL"), 1000)
    await done
    clearTimeout(force)
    process.off("SIGINT", stop)
    process.off("SIGTERM", stop)
  }
  if (left) throw Error("Capture interrupted. Check System Audio Recording permission.\n" + logs)
  if (!audible) throw Error("Only silence. Check playback and System Audio Recording permission for the calling app.")
}

export async function capture(duration: number, out: string) {
  if (duration < 0.01 || duration > 1200) throw Error("Capture requires 0.01 to 1200 seconds")
  let track
  const file = await output(out, async dir => {
    const path = join(dir, "input.pcm")
    const now = spotify()
    await record(path, duration)
    track = await now
    return ["-f", "s16le", "-ar", String(rate), "-ac", "1", "-i", path]
  })
  return { ...file, spotify: track }
}
