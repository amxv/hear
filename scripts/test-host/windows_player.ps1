# A media player that plays nothing, for windows_players.py. Needs Windows
# PowerShell 5.1.
#
# Reads one JSON object per line and shows it in the media controls of Windows.
# Prints a line once that is done. Ends with its input.
$ErrorActionPreference = 'Stop'
[void][Windows.Media.Playback.MediaPlayer, Windows.Media.Playback, ContentType = WindowsRuntime]
[void][Windows.Media.SystemMediaTransportControlsTimelineProperties, Windows.Media, ContentType = WindowsRuntime]
$player = New-Object Windows.Media.Playback.MediaPlayer
$player.CommandManager.IsEnabled = $false
$controls = $player.SystemMediaTransportControls
$controls.IsPlayEnabled = $true
$controls.IsPauseEnabled = $true
while ($null -ne ($line = [Console]::In.ReadLine())) {
    $said = $line | ConvertFrom-Json
    $controls.IsEnabled = $true
    $controls.PlaybackStatus = $said.state
    $shown = $controls.DisplayUpdater
    $shown.ClearAll()
    $shown.Type = 'Music'
    if ($said.title) { $shown.MusicProperties.Title = $said.title }
    if ($said.artist) { $shown.MusicProperties.Artist = $said.artist }
    if ($said.album) { $shown.MusicProperties.AlbumTitle = $said.album }
    if ($said.albumArtist) { $shown.MusicProperties.AlbumArtist = $said.albumArtist }
    if ($said.track) { $shown.MusicProperties.TrackNumber = $said.track }
    $shown.Update()
    if ($said.duration) {
        $time = New-Object Windows.Media.SystemMediaTransportControlsTimelineProperties
        $time.StartTime = [TimeSpan]::Zero
        $time.MinSeekTime = [TimeSpan]::Zero
        $time.Position = [TimeSpan]::FromSeconds($said.position)
        $time.EndTime = [TimeSpan]::FromSeconds($said.duration)
        $time.MaxSeekTime = $time.EndTime
        $controls.UpdateTimelineProperties($time)
    }
    [Console]::Out.WriteLine('shown')
}
