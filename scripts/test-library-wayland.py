#!/usr/bin/env python3
"""用 dbus-run-session 启动；只连接隔离的无头 Weston 和模拟的截图 Portal。"""
import os
import subprocess as sp
import tempfile
import time
from pathlib import Path

import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib


class Request(dbus.service.Object):
    @dbus.service.signal('org.freedesktop.portal.Request', signature='ua{sv}')
    def Response(self, status, results):
        pass


class Portal(dbus.service.Object):
    called = False

    @dbus.service.method('org.freedesktop.DBus.Properties', in_signature='s', out_signature='a{sv}')
    def GetAll(self, interface):
        return {'version': self.Get(interface, 'version')}

    @dbus.service.method('org.freedesktop.DBus.Properties', in_signature='ss', out_signature='v')
    def Get(self, interface, key):
        assert interface == 'org.freedesktop.portal.Screenshot' and key == 'version'
        return dbus.UInt32(2)

    @dbus.service.method('org.freedesktop.portal.Screenshot', in_signature='sa{sv}',
                         out_signature='o', sender_keyword='sender')
    def Screenshot(self, parent, options, sender):
        assert options['interactive'] and options['modal']
        path = '/org/freedesktop/portal/desktop/request/' + sender[1:].replace('.', '_') + '/' + options['handle_token']
        self.request = Request(bus, path)
        self.called = True
        GLib.timeout_add(100, lambda: self.request.Response(1, {}))
        return path


with tempfile.TemporaryDirectory() as temp:
    os.environ.pop('DISPLAY', None)
    os.environ.pop('WAYLAND_SOCKET', None)
    os.environ.update(XDG_RUNTIME_DIR=temp, XDG_SESSION_TYPE='wayland', WAYLAND_DISPLAY='snapkit-test')
    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    name = dbus.service.BusName('org.freedesktop.portal.Desktop', bus, do_not_queue=True)
    portal = Portal(bus, '/org/freedesktop/portal/desktop')
    weston = sp.Popen(['weston', '--backend=headless-backend.so', '--socket=snapkit-test', '--idle-time=0'])
    try:
        for _ in range(100):
            if (Path(temp) / 'snapkit-test').is_socket():
                break
            assert weston.poll() is None
            time.sleep(0.05)
        else:
            raise TimeoutError('Weston 未启动')
        js = """
            import assert from 'node:assert/strict'
            import {snapkit} from '@chaitin/snapkit'
            await snapkit.init()
            assert.equal(await snapkit.capture(), null)
        """
        with sp.Popen(['node', '--input-type=module', '-e', js]) as client:
            deadline = time.monotonic() + 35
            while client.poll() is None:
                GLib.MainContext.default().iteration(False)
                if time.monotonic() > deadline:
                    client.kill()
                    raise TimeoutError('Wayland 截图请求未返回')
                time.sleep(0.01)
            assert client.returncode == 0 and portal.called
        print('Wayland：无 X11 的真实 Weston 初始化、交互式 Portal 请求与取消通过')
    finally:
        weston.terminate()
        weston.wait(timeout=5)
