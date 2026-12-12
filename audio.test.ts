import { afterAll, expect, test } from "bun:test"
import { mkdtempSync, readdirSync, rmSync, statSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { edit, formats, inspect, seconds, size } from "./audio"
import { defaultExtension } from "./mac"

test("automatic capture format fits listener limit", () => {
  expect(defaultExtension(10)).toBe(".wav")
  expect(defaultExtension(546)).toBe(".wav")
  expect(defaultExtension(547)).toBe(".mp3")
  expect(defaultExtension(1200)).toBe(".mp3")
})

const dir = mkdtempSync(join(tmpdir(), "hear-tests-"))
afterAll(() => rmSync(dir, { recursive: true, force: true }))
const input = join(dir, "a track.wav")
const tone = Bun.spawnSync(["ffmpeg", "-v", "error", "-f", "lavfi", "-i",
  "sine=frequency=330:duration=2", "-ac", "2", "-metadata", "title=Test track", input])
if (!tone.success) throw Error(tone.stderr.toString())

test("timestamps and sizes", () => {
  expect(seconds("1:02:03.25")).toBe(3723.25)
  expect(seconds("0:12.5")).toBe(12.5)
  for (const value of ["", "-1", "1:60", "a", "1::1", "2e10"])
    expect(() => seconds(value)).toThrow()
  expect(size(512)).toBe("512 B")
  expect(size(1572864)).toBe("1.5 MiB")
})

test("file tags and exact size", () => {
  expect(inspect(input)).toMatchObject({
    seconds: 2, bytes: statSync(input).size, channels: 2, tags: { title: "Test track" },
  })
})

test("cut through CLI with JSON output", () => {
  const out = join(dir, "cut.wav")
  const p = Bun.spawnSync([process.execPath, join(import.meta.dir, "hear.ts"), "cut",
    input, "0:00.25", "1.5", out, "--json"])
  expect(p.exitCode).toBe(0)
  expect(JSON.parse(p.stdout.toString())).toMatchObject({
    path: out, seconds: 1.25, bytes: statSync(out).size, channels: 2,
  })
})

for (const ext of formats.split(", ")) {
  test("convert to " + ext, async () => {
    const info = await edit(input, join(dir, "converted." + ext))
    expect(info.bytes).toBeGreaterThan(0)
    expect(info.seconds).toBeCloseTo(2, 0)
    expect(info.channels).toBe(2)
  })
}

test("reject invalid edits and clean up failed encodes", async () => {
  const out = join(dir, "missing.wav")
  await expect(edit(input, input)).rejects.toThrow("already exists")
  await expect(edit(input, out, 1, 0)).rejects.toThrow("after start")
  await expect(edit(input, out + ".bad")).rejects.toThrow("extension")
  await expect(edit(input, out, 3, 4)).rejects.toThrow()
  expect(readdirSync(dir).filter(f => f.startsWith(".hear-") || f === "missing.wav")).toEqual([])
})
