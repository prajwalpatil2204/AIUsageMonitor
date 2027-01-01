#!/usr/bin/env python3
"""A stand-in for the desktop's tray host, for the Linux smoke test.

It claims org.kde.StatusNotifierWatcher on the session bus, the name every
StatusNotifierItem (tray icon) registers with, and writes the list of registered
items to the file given as the first argument. Used only in CI and tests.
"""
import asyncio
import json
import sys

from dbus_next import BusType
from dbus_next.aio import MessageBus
from dbus_next.service import PropertyAccess, ServiceInterface, dbus_property, method

OUT = sys.argv[1]


class Watcher(ServiceInterface):
    def __init__(self):
        super().__init__("org.kde.StatusNotifierWatcher")
        self.items = []
        self.hosts = []

    def _save(self):
        with open(OUT, "w") as f:
            json.dump({"items": self.items, "hosts": self.hosts}, f)

    @method()
    def RegisterStatusNotifierItem(self, service: "s"):
        self.items.append(service)
        self._save()

    @method()
    def RegisterStatusNotifierHost(self, service: "s"):
        self.hosts.append(service)
        self._save()

    @dbus_property(access=PropertyAccess.READ)
    def RegisteredStatusNotifierItems(self) -> "as":
        return self.items

    @dbus_property(access=PropertyAccess.READ)
    def IsStatusNotifierHostRegistered(self) -> "b":
        return True

    @dbus_property(access=PropertyAccess.READ)
    def ProtocolVersion(self) -> "i":
        return 0


async def main():
    bus = await MessageBus(bus_type=BusType.SESSION).connect()
    bus.export("/StatusNotifierWatcher", Watcher())
    await bus.request_name("org.kde.StatusNotifierWatcher")
    await asyncio.Event().wait()


asyncio.run(main())
