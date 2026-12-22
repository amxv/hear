// A scriptable media player that plays nothing, for macos_players.py. It answers the
// questions Spotify answers, from a JSON file that is read again for every question.
//
// usage: player STATE_FILE
import AppKit

func said(_ key: String) -> Any? {
    let data = try? Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1]))
    let object = data.flatMap { try? JSONSerialization.jsonObject(with: $0) }
    return (object as? [String: Any])?[key]
}

@objc(TestTrack) class TestTrack: NSObject {
    @objc var trackId: String? { said("id") as? String }
    @objc var name: String? { said("name") as? String }
    @objc var artist: String? { said("artist") as? String }
    @objc var album: String? { said("album") as? String }
    @objc var albumArtist: String? { said("albumArtist") as? String }
    @objc var trackNumber: NSNumber? { said("trackNumber") as? NSNumber }
    @objc var discNumber: NSNumber? { said("discNumber") as? NSNumber }
    @objc var duration: NSNumber? { said("duration") as? NSNumber }
    @objc var spotifyUrl: String? { said("spotifyUrl") as? String }
    @objc var artworkUrl: String? { said("artworkUrl") as? String }
}

@objc(TestApplication) class TestApplication: NSApplication {
    @objc let currentTrack = TestTrack()
    @objc var playerPosition: NSNumber? { said("position") as? NSNumber }
    @objc var playerState: NSNumber {
        let codes = ["playing": "kPSP", "paused": "kPSp", "stopped": "kPSS"]
        let code = codes[said("state") as? String ?? ""] ?? "kPSS"
        return NSNumber(value: code.utf8.reduce(UInt32(0)) { $0 << 8 | UInt32($1) })
    }
}

let app = TestApplication.shared
app.setActivationPolicy(.prohibited)
app.run()
