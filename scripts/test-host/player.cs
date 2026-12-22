// Plays WAV files on Windows, for windows_targets.py.
//
// usage: player [child] [SECONDS FILE]...
//
// Waits, plays each file in turn and then stays until it is killed. With
// "child" it does nothing itself and starts a copy of itself that plays.
using System;
using System.Diagnostics;
using System.Globalization;
using System.Linq;
using System.Media;
using System.Threading;

static class Player
{
    static void Main(string[] args)
    {
        if (args.Length > 0 && args[0] == "child")
        {
            var rest = args.Skip(1).Select(arg => "\"" + arg + "\"");
            var start = new ProcessStartInfo(Process.GetCurrentProcess().MainModule.FileName, string.Join(" ", rest));
            start.UseShellExecute = false;
            Process.Start(start);
        }
        else
        {
            for (var i = 0; i + 1 < args.Length; i += 2)
            {
                Thread.Sleep(TimeSpan.FromSeconds(double.Parse(args[i], CultureInfo.InvariantCulture)));
                new SoundPlayer(args[i + 1]).PlaySync();
            }
        }
        Thread.Sleep(Timeout.Infinite);
    }
}
