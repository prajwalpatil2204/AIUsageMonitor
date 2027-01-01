#!/usr/bin/env python3
"""A stand-in for the desktop's notification server, for the Linux smoke test.

It claims org.freedesktop.Notifications on the session bus and appends every
notification (title and text) to the file given as the first argument.
"""
import asyncio
import json
import sys

from dbus_next import BusType
from dbus_next.aio import MessageBus
from dbus_next.service import ServiceInterface, method

OUT = sys.argv[1]
next_id = [1]


class Notifications(ServiceInterface):
    def __init__(self):
        super().__init__("org.freedesktop.Notifications")

    @method()
    def GetCapabilities(self) -> "as":
        return ["body"]

    @method()
    def GetServerInformation(self) -> "ssss":
        return ["stand-in", "TokenPulse tests", "1", "1.2"]

    @method()
    def Notify(self, app_name: "s", replaces_id: "u", app_icon: "s", summary: "s",
               body: "s", actions: "as", hints: "a{sv}", expire_timeout: "i") -> "u":
        with open(OUT, "a") as f:
            f.write(json.dumps({"summary": summary, "body": body}) + "\n")
        next_id[0] += 1
        return next_id[0]

    @method()
    def CloseNotification(self, id: "u"):
        pass


async def main():
    bus = await MessageBus(bus_type=BusType.SESSION).connect()
    bus.export("/org/freedesktop/Notifications", Notifications())
    await bus.request_name("org.freedesktop.Notifications")
    await asyncio.Event().wait()


asyncio.run(main())
