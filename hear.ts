#!/usr/bin/env bun
import { join } from "node:path"
import { tmpdir } from "node:os"
import { edit, formats, inspect, seconds } from "./audio"
import { capture, defaultExtension, spotify } from "./mac"

const help = `hear   Listen to the Mac's default audio output

  hear                            Record the next 10 seconds to a temporary WAV
  hear 5                          Record 5 seconds and show Spotify at the start
  hear record [seconds] [out]     Choose duration and output, e.g. hear record 8 clip.m4a
  hear now                        Show Spotify playback and track details
  hear info FILE                  Show size, duration, audio format and tags
  hear cut FILE START END OUT     Extract a range, e.g. hear cut mix.mp3 1:05 1:12 hook.wav
  hear convert FILE OUT           Convert by extension, e.g. hear convert hook.wav hook.mp3

Times accept seconds or [HH:]MM:SS with decimals. Append --json for scripts.
Outputs: ${formats}. Existing files are never replaced.`

function clock(n: number) {
  return Math.floor(n / 60) + ":" + String(Math.floor(n % 60)).padStart(2, "0")
}

async function main(args: string[]) {
  const [cmd = "record", ...rest] = args
  if (["help", "--help", "-h"].includes(cmd)) return
  if (cmd === "now" && !rest.length) return { spotify: await spotify() }
  if (cmd === "info" && rest.length === 1) return inspect(rest[0])
  if (cmd === "convert" && rest.length === 2) return edit(rest[0], rest[1])
  if (cmd === "cut" && rest.length === 4)
    return edit(rest[0], rest[3], seconds(rest[1]), seconds(rest[2]))
  if (cmd === "record" || /^\d/.test(cmd)) {
    const params = cmd === "record" ? rest : args
    if (params.length <= 2) {
      const duration = seconds(params[0] ?? "10")
      const path = params[1] ?? join(tmpdir(), "hear-" + crypto.randomUUID() + defaultExtension(duration))
      return capture(duration, path)
    }
  }
  throw Error("Unexpected command or arguments. Try hear --help")
}

const args = Bun.argv.slice(2)
const json = args.includes("--json")
process.umask(0o077)
try {
  const result = await main(args.filter(arg => arg !== "--json"))
  if (!result) console.log(help)
  else if (json) console.log(JSON.stringify(result))
  else {
    if ("path" in result) {
      const { path, size, seconds, codec, sampleRate, channels, tags } = result
      console.log(path)
      console.log([size, seconds && seconds.toFixed(3) + " s", codec,
        sampleRate + " Hz", channels === 1 ? "mono" : channels === 2 ? "stereo" : channels + " ch"]
        .filter(Boolean).join(" · "))
      if (tags.title) console.log([tags.title, tags.artist, tags.album].filter(Boolean).join(" · "))
    }
    if ("spotify" in result) {
      const s = result.spotify
      console.log(["Spotify " + s.state, s.title, s.artist, s.album, s.error].filter(Boolean).join(" · "))
      if (s.title) console.log([clock(s.position) + " / " + clock(s.duration),
        s.albumArtist && "Album artist " + s.albumArtist, "Disc " + s.disc, "Track " + s.track,
        s.url ?? s.uri].filter(Boolean).join(" · "))
    }
  }
  if (result && !("path" in result) && result.spotify.error) process.exitCode = 1
} catch (e) {
  const error = e instanceof Error ? e.message : String(e)
  console.error(json ? JSON.stringify({ error }) : "hear: " + error)
  process.exitCode = 1
}
