"""Check Windows keyboard focus after clicking outside or leaving a native browser.

Run on an interactive test desktop with hc and Node.js on PATH:
    py -3 tests/browser_focus_live.py path/to/herdr-app.exe

The test takes the foreground briefly and creates its own App home and core.
It sends no keyboard or pointer events to other apps.
"""
import ctypes as c
from ctypes import wintypes as w
import http.server
import json
import os
from pathlib import Path
import subprocess as sp
import sys
import tempfile
import threading
import time
import uuid


class Page(http.server.BaseHTTPRequestHandler):
    loaded = threading.Event()

    def do_GET(self):
        self.send_response(200)
        self.send_header('Content-Type', 'text/html')
        self.end_headers()
        self.wfile.write(b'<!doctype html><title>Focus fixture</title><input autofocus>')
        if self.path == '/focus':
            self.loaded.set()


def wait_for(predicate, description, timeout=15):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(0.1)
    raise AssertionError(description)


class Desktop:
    class GUIThreadInfo(c.Structure):
        _fields_ = [('size', w.DWORD), ('flags', w.DWORD)] + [
            (name, w.HWND) for name in ('active', 'focus', 'capture', 'menu', 'move', 'caret')
        ] + [('rect', w.RECT)]

    def __init__(self):
        user = c.WinDLL('user32', use_last_error=True)
        kernel = c.WinDLL('kernel32', use_last_error=True)
        self.callback = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)

        def bind(dll, name, result, *args):
            fn = getattr(dll, name)
            fn.restype, fn.argtypes = result, args
            return fn

        self.enum = bind(user, 'EnumWindows', w.BOOL, self.callback, w.LPARAM)
        self.children = bind(user, 'EnumChildWindows', w.BOOL, w.HWND, self.callback, w.LPARAM)
        self.owner = bind(user, 'GetWindowThreadProcessId', w.DWORD, w.HWND, c.POINTER(w.DWORD))
        self.class_name = bind(user, 'GetClassNameW', c.c_int, w.HWND, w.LPWSTR, c.c_int)
        self.visible = bind(user, 'IsWindowVisible', w.BOOL, w.HWND)
        self.is_child = bind(user, 'IsChild', w.BOOL, w.HWND, w.HWND)
        self.foreground = bind(user, 'GetForegroundWindow', w.HWND)
        self.activate = bind(user, 'SetForegroundWindow', w.BOOL, w.HWND)
        self.set_focus = bind(user, 'SetFocus', w.HWND, w.HWND)
        self.attach = bind(user, 'AttachThreadInput', w.BOOL, w.DWORD, w.DWORD, w.BOOL)
        self.thread = bind(kernel, 'GetCurrentThreadId', w.DWORD)
        self.gui = bind(user, 'GetGUIThreadInfo', w.BOOL, w.DWORD, c.POINTER(self.GUIThreadInfo))
        self.window_rect = bind(user, 'GetWindowRect', w.BOOL, w.HWND, c.POINTER(w.RECT))
        self.screen_to_client = bind(user, 'ScreenToClient', w.BOOL, w.HWND, c.POINTER(w.POINT))
        self.send = bind(user, 'SendMessageTimeoutW', w.LPARAM, w.HWND, w.UINT, w.WPARAM,
                         w.LPARAM, w.UINT, w.UINT, c.POINTER(c.c_size_t))

    def find(self, class_name, parent=None, pid=None):
        matches = []

        @self.callback
        def visit(hwnd, _):
            owner = w.DWORD()
            self.owner(hwnd, c.byref(owner))
            name = c.create_unicode_buffer(128)
            self.class_name(hwnd, name, len(name))
            if self.visible(hwnd) and name.value == class_name and (pid is None or owner.value == pid):
                matches.append(hwnd)
            return True

        if parent:
            self.children(parent, visit, 0)
        else:
            self.enum(visit, 0)
        return next(iter(matches), None)

    def focused(self, host):
        info = self.GUIThreadInfo(size=c.sizeof(self.GUIThreadInfo))
        if not self.gui(self.owner(host, None), c.byref(info)):
            raise c.WinError(c.get_last_error())
        return info.focus

    def focus_child(self, hwnd):
        own, target = self.thread(), self.owner(hwnd, None)
        if not self.attach(own, target, True):
            raise c.WinError(c.get_last_error())
        try:
            self.set_focus(hwnd)
        finally:
            self.attach(own, target, False)

    def click_sidebar(self, host, container):
        rect = w.RECT()
        if not self.window_rect(container, c.byref(rect)):
            raise c.WinError(c.get_last_error())
        point = w.POINT(rect.left, (rect.top + rect.bottom) // 2)
        if not self.screen_to_client(host, c.byref(point)):
            raise c.WinError(c.get_last_error())
        assert point.x > 0 and point.y > 0, 'Fixture needs a native sidebar to the left of the page'
        position = (point.y << 16) | (point.x // 2)
        result = c.c_size_t()
        for message, buttons in ((0x0201, 1), (0x0202, 0)):  # WM_LBUTTONDOWN / WM_LBUTTONUP
            if not self.send(host, message, buttons, position, 2, 2000, c.byref(result)):
                raise c.WinError(c.get_last_error())


def check(exe, root, page):
    home = root / 'home'
    home.mkdir()
    (home / 'shared.json').write_text(json.dumps({'layout': 'main', 'frame.welcomed': 'skipped'}))
    env = dict(os.environ, HERDR_APP_HOME=str(home), HC_SESSION=f'webview-{uuid.uuid4().hex[:12]}',
               XDG_CONFIG_HOME=str(root / 'config'), XDG_STATE_HOME=str(root / 'state'),
               PI_CODING_AGENT_DIR=str(root / 'pi-agent'))
    for key in ('HC_SOCKET', 'HC_TERMINAL_ID', 'HC_TERMINAL_SOCKET', 'HC_SCOPE'):
        env.pop(key, None)

    def cli(*args):
        result = sp.run(args, env=env, text=True, capture_output=True, timeout=15,
                        creationflags=sp.CREATE_NO_WINDOW)
        if result.returncode:
            raise sp.CalledProcessError(result.returncode, args, result.stdout, result.stderr)
        return result.stdout

    def do(command, **kwargs):
        return json.loads(cli(exe, 'do', command, json.dumps(kwargs)) or '{}')

    def ready():
        try:
            return json.loads(cli(exe, 'status'))
        except (sp.CalledProcessError, ValueError):
            return None

    desktop = Desktop()
    previous = desktop.foreground()
    cli('hc', 'server', 'start')
    app = None
    try:
        assert json.loads(cli('hc', 'machine', 'ls', '--json'))['machines'] == []
        scratch = cli('hc', 'exec', '--timeout', '10', '--', 'node', '-e',
                      'process.stdout.write(JSON.stringify(process.env.PI_CODING_AGENT_DIR ?? null))')
        assert json.loads(scratch) == env['PI_CODING_AGENT_DIR'], 'Core is not using the scratch Pi directory'
        app = sp.Popen([exe], env=env, stdin=sp.DEVNULL)
        wait_for(ready, 'Herdr IPC did not start', 60)
        host = wait_for(lambda: desktop.find('Zed::Window', pid=app.pid), 'Herdr window did not open')
        if desktop.foreground() != host:
            desktop.activate(host)
        wait_for(lambda: desktop.foreground() == host, 'Herdr could not take foreground')
        terminal = do('space.new', name='Focus fixture', folder=str(root))
        for transition in ('close', 'switch'):
            Page.loaded.clear()
            def open_browser():
                try:
                    return do('app.open', mod='linear-browser', reuse='none', space=terminal['space'],
                              props={'url': page}, **{'for': terminal['terminal']})
                except sp.CalledProcessError as error:
                    # The space command can reply before the App sees the new live terminal.
                    if json.loads(error.stdout).get('error') == f'no terminal {json.dumps(terminal["terminal"])}':
                        return None
                    raise RuntimeError(error.stdout or error.stderr) from error

            browser = wait_for(open_browser, 'Herdr did not adopt the origin terminal')
            container = wait_for(lambda: desktop.find('WRY_WEBVIEW', parent=host), 'WebView2 did not open')
            if not Page.loaded.wait(10):
                raise AssertionError('The fixture page did not load')
            child = wait_for(lambda: desktop.find('Chrome_WidgetWin_0', parent=container), 'No WebView2 child')
            assert desktop.foreground() == host, 'The test window lost foreground before the transition'
            desktop.focus_child(child)
            wait_for(lambda: desktop.is_child(container, desktop.focused(host)), 'WebView2 did not take focus')
            if transition == 'close':
                desktop.click_sidebar(host, container)
                assert desktop.foreground() == host, 'The test window lost foreground during the click'
                wait_for(lambda: desktop.focused(host) == host,
                         'native click: keyboard focus did not return to Herdr', 2)
                assert desktop.visible(container), 'The native click hid WebView2'
                print('PASS: native click returned keyboard focus without hiding WebView2', flush=True)
                desktop.focus_child(child)
                wait_for(lambda: desktop.is_child(container, desktop.focused(host)),
                         'WebView2 could not take focus again')
            if transition == 'close':
                do('tab.close', id=browser['tab'], confirmed=True)
            else:
                do('tab.select', id=terminal['tab'])
            wait_for(lambda: not desktop.visible(container), f'{transition}: WebView2 stayed visible')
            assert desktop.foreground() == host, f'{transition}: the test window lost foreground'
            wait_for(lambda: desktop.focused(host) == host, f'{transition}: keyboard focus did not return to Herdr', 2)
            assert json.loads(cli(exe, 'status'))['tab'] == terminal['tab']
            print(f'PASS: {transition} returned keyboard focus to Herdr', flush=True)
    finally:
        try:
            if app is not None and app.poll() is None:
                try:
                    do('app.quit')
                    app.wait(timeout=5)
                finally:
                    if app.poll() is None:
                        app.terminate()
                        app.wait(timeout=5)
        finally:
            if previous and not desktop.foreground():
                desktop.activate(previous)
            try:
                for terminal in json.loads(cli('hc', 'ls', '--json')).get('terminals', []):
                    cli('hc', 'kill', terminal['address'])
                    cli('hc', 'rm', terminal['address'])
            finally:
                cli('hc', 'server', 'stop')


if __name__ == '__main__':
    if os.name != 'nt' or len(sys.argv) != 2:
        sys.exit(__doc__)
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Page)
    with server, tempfile.TemporaryDirectory(prefix='herdr-browser-focus-') as root:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            check(str(Path(sys.argv[1]).resolve(strict=True)), Path(root), f'http://127.0.0.1:{server.server_port}/focus')
        finally:
            server.shutdown()
