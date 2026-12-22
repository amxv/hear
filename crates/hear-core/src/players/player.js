// Asks one player what it plays. Run by osascript with a bundle identifier.
//
// Prints one JSON object per line, as macos.rs reads them. A player is addressed by
// its process ID: macOS starts an application that is addressed by name.
ObjC.import('AppKit')
ObjC.bindFunction('AEDeterminePermissionToAutomateTarget',
  ['int', ['void *', 'unsigned int', 'unsigned int', 'bool']])

const NOT_PERMITTED = -1743, CONSENT_NEEDED = -1744, ANY = 0x2a2a2a2a // '****'
// Not permitted, timed out, not running and connection lost.
const FATAL = [NOT_PERMITTED, -1712, -600, -609]

function print(line) {
  $.NSFileHandle.fileHandleWithStandardOutput.writeData(
    $(JSON.stringify(line) + '\n').dataUsingEncoding($.NSUTF8StringEncoding))
}

// A value the player has, or null.
function get(read) {
  try {
    return read() ?? null
  } catch (error) {
    if (FATAL.includes(error.errorNumber)) throw error
    return null
  }
}

function track(player, pid, spotify) {
  const state = player.playerState()
  if (state === 'stopped') return {is: 'open', pid, state}
  const current = player.currentTrack
  const id = () => get(() => spotify ? current.id() : current.persistentID())
  const before = id()
  const duration = get(() => current.duration())
  const answer = {
    is: 'open', pid, state,
    title: get(() => current.name()),
    artist: get(() => current.artist()),
    album: get(() => current.album()),
    albumArtist: get(() => current.albumArtist()),
    track: get(() => current.trackNumber()),
    disc: get(() => current.discNumber()),
    position: get(() => player.playerPosition()),
    duration: spotify && duration !== null ? duration / 1000 : duration,
    uri: spotify ? get(() => current.spotifyUrl()) : null,
    artwork: spotify ? get(() => current.artworkUrl()) : null,
  }
  // Every value is a question of its own, and the next track may have begun.
  return id() === before ? answer : null
}

function run([bundle]) {
  const running = $.NSRunningApplication.runningApplicationsWithBundleIdentifier(bundle).js
  if (!running.length) return print({is: 'closed'})
  const pid = running[0].processIdentifier
  const target = $.NSAppleEventDescriptor.descriptorWithProcessIdentifier(pid)
  const permission = $.AEDeterminePermissionToAutomateTarget(target.aeDesc, ANY, ANY, false)
  if (permission === NOT_PERMITTED) return print({is: 'failed', code: permission, message: ''})
  if (permission === CONSENT_NEEDED) print({is: 'prompting'})
  try {
    const player = Application(pid)
    let answer = null
    for (let tries = 0; !answer && tries < 5; tries++) {
      answer = track(player, pid, !bundle.startsWith('com.apple.'))
    }
    print(answer ?? {is: 'failed', code: 0, message: 'the track keeps changing'})
  } catch (error) {
    print({is: 'failed', code: error.errorNumber ?? 0, message: String(error.message)})
  }
}
