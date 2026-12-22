#!/usr/bin/env python3
"""A media player on D-Bus that plays nothing, for linux_players.py.

usage: linux_player.py NAME LOG [JSON]

Owns org.mpris.MediaPlayer2.NAME and answers with the player properties in the
JSON object, whose metadata is under "Metadata". With "stall" it never answers.
Prints a line once it can be found and notes every call in the file LOG.
"""

import json
import sys
import time

import dbus
import dbus.service
from dbus.mainloop.glib import DBusGMainLoop
from gi.repository import GLib

PROPERTIES = "org.freedesktop.DBus.Properties"
NAME, LOG = sys.argv[1:3]
SPEC = json.loads(sys.argv[3]) if len(sys.argv) > 3 else {}
TYPES = {"mpris:length": dbus.Int64, "mpris:trackid": dbus.ObjectPath}

metadata = {
    key: dbus.Array(value, signature="s") if isinstance(value, list) else TYPES.get(key, lambda same: same)(value)
    for key, value in SPEC.pop("Metadata", {}).items()
}
stall = SPEC.pop("stall", False)
if "Position" in SPEC:
    SPEC["Position"] = dbus.Int64(SPEC["Position"])
if metadata:
    SPEC["Metadata"] = dbus.Dictionary(metadata, signature="sv")


class Player(dbus.service.Object):
    def note(self, call):
        with open(LOG, "a") as log:
            log.write(call + "\n")

    @dbus.service.method(PROPERTIES, in_signature="ss", out_signature="v")
    def Get(self, interface, name):
        self.note(f"Get {name}")
        if name != "Identity" or "NoIdentity" in NAME:
            raise dbus.exceptions.DBusException("no such property")
        return NAME.split(".")[0].title() + " Player"

    @dbus.service.method(PROPERTIES, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        self.note(f"GetAll {interface}")
        return dbus.Dictionary(SPEC, signature="sv")


DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
owned = dbus.service.BusName(f"org.mpris.MediaPlayer2.{NAME}", bus)
player = Player(bus, "/org/mpris/MediaPlayer2")
print("open", flush=True)
if stall:
    time.sleep(3600)
GLib.MainLoop().run()
