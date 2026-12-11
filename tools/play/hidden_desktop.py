"""Runs `r-interface play` windows (or anything else) on a Windows desktop of their own, and drives them with posted window
messages: checks that need a real window, run while someone works at the PC without showing them anything.

    python tools/play/hidden_desktop.py run [--desktop NAME] [--cwd DIR] [--env NAME=VALUE ...] [--timeout S] -- <command ...>
    python tools/play/hidden_desktop.py where     # this process's desktop, the input desktop, whether they differ
    python tools/play/hidden_desktop.py find      # (on a desktop of its own) the r-interface play window: handle, pid, client, scale

`run` makes a desktop (CreateDesktop; NAME defaults to `r-interface-hidden-<pid>`), starts the command there
(STARTUPINFO.lpDesktop), relays its output to ours and exits with its exit code. Start the driver itself there: what
it starts (the app, `r-interface play`) inherits the desktop, and its window lookups and messages stay on it. Nothing on that
desktop is shown on a monitor or takes the keyboard focus. The command and all it starts run in a job that is killed
when `run` exits, and the desktop goes with its last process.

The driver, on that desktop:

    import hidden_desktop
    window = hidden_desktop.Window.wait(viewport=(1600, 900))   # the r-interface play window, its viewport in GUI pixels
    window.click(900, 689)          # GUI pixels: where r-interface draws the frame in the window (letterboxed) is worked out
    window.key('W', 2.0)            # held 2 s: WM_KEYDOWN / WM_KEYUP with the key's scan code
    window.text('hello')            # WM_CHAR
    window.wheel(-1, 800, 450)
    window.motion(30, 0)            # a locked mouse's raw motion: R_INTERFACE_PLAY_INPUT_SCRIPT (docs/play.md)
    window.close()

Every input is a posted window message, which winit translates as it does real input; the driver never sends OS input
(SendInput), moves or clips the cursor, or brings a window to the front: the cursor, its clip and the clipboard belong
to the window station, shared with the desktop on the monitors. It refuses to run on the input desktop. `r-interface play`
notices it is on a desktop of its own and leaves those alone too (docs/play.md, "On a desktop of its own").

That desktop's mouse is never over the window, so each move that enters it is followed by a leave (winit's
TrackMouseEvent): a press goes right after a move to its point, and a click's press and release go together.
"""
import ctypes
import ctypes.wintypes as wt
import json
import os
import sys
import threading
import time

kernel32 = ctypes.WinDLL('kernel32', use_last_error=True)
user32 = ctypes.WinDLL('user32', use_last_error=True)
# (per-monitor v2: client rects in the window's own pixels)
user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))

DESKTOP_ALL = 0x01FF | 0x000F0000
CREATE_SUSPENDED = 0x00000004
CREATE_NO_WINDOW = 0x08000000
CREATE_BREAKAWAY_FROM_JOB = 0x01000000
STARTF_USESHOWWINDOW = 0x00000001
STARTF_USESTDHANDLES = 0x00000100
SW_SHOWNOACTIVATE = 4
UOI_NAME = 2
WAIT_TIMEOUT = 0x102
JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x00002000
JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS = 9


class STARTUPINFOW(ctypes.Structure):
    _fields_ = [('cb', wt.DWORD), ('lpReserved', wt.LPWSTR), ('lpDesktop', wt.LPWSTR), ('lpTitle', wt.LPWSTR),
                ('dwX', wt.DWORD), ('dwY', wt.DWORD), ('dwXSize', wt.DWORD), ('dwYSize', wt.DWORD),
                ('dwXCountChars', wt.DWORD), ('dwYCountChars', wt.DWORD), ('dwFillAttribute', wt.DWORD),
                ('dwFlags', wt.DWORD), ('wShowWindow', wt.WORD), ('cbReserved2', wt.WORD),
                ('lpReserved2', ctypes.c_void_p), ('hStdInput', wt.HANDLE), ('hStdOutput', wt.HANDLE),
                ('hStdError', wt.HANDLE)]


class PROCESS_INFORMATION(ctypes.Structure):
    _fields_ = [('hProcess', wt.HANDLE), ('hThread', wt.HANDLE), ('dwProcessId', wt.DWORD), ('dwThreadId', wt.DWORD)]


class IO_COUNTERS(ctypes.Structure):
    _fields_ = [(name, ctypes.c_ulonglong) for name in ('reads', 'writes', 'others', 'read_bytes', 'write_bytes', 'other_bytes')]


class JOBOBJECT_BASIC_LIMIT_INFORMATION(ctypes.Structure):
    _fields_ = [('PerProcessUserTimeLimit', ctypes.c_longlong), ('PerJobUserTimeLimit', ctypes.c_longlong),
                ('LimitFlags', wt.DWORD), ('MinimumWorkingSetSize', ctypes.c_size_t),
                ('MaximumWorkingSetSize', ctypes.c_size_t), ('ActiveProcessLimit', wt.DWORD),
                ('Affinity', ctypes.c_size_t), ('PriorityClass', wt.DWORD), ('SchedulingClass', wt.DWORD)]


class JOBOBJECT_EXTENDED_LIMIT_INFORMATION(ctypes.Structure):
    _fields_ = [('BasicLimitInformation', JOBOBJECT_BASIC_LIMIT_INFORMATION), ('IoInfo', IO_COUNTERS),
                ('ProcessMemoryLimit', ctypes.c_size_t), ('JobMemoryLimit', ctypes.c_size_t),
                ('PeakProcessMemoryUsed', ctypes.c_size_t), ('PeakJobMemoryUsed', ctypes.c_size_t)]


user32.CreateDesktopW.restype = wt.HANDLE
user32.CreateDesktopW.argtypes = [wt.LPCWSTR, wt.LPCWSTR, ctypes.c_void_p, wt.DWORD, wt.DWORD, ctypes.c_void_p]
user32.CloseDesktop.argtypes = [wt.HANDLE]
user32.GetThreadDesktop.restype = wt.HANDLE
user32.GetThreadDesktop.argtypes = [wt.DWORD]
user32.OpenInputDesktop.restype = wt.HANDLE
user32.OpenInputDesktop.argtypes = [wt.DWORD, wt.BOOL, wt.DWORD]
user32.GetUserObjectInformationW.argtypes = [wt.HANDLE, ctypes.c_int, ctypes.c_void_p, wt.DWORD, ctypes.POINTER(wt.DWORD)]
user32.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
user32.GetDpiForWindow.argtypes = [wt.HWND]
user32.GetClientRect.argtypes = [wt.HWND, ctypes.POINTER(wt.RECT)]
user32.GetWindowThreadProcessId.argtypes = [wt.HWND, ctypes.POINTER(wt.DWORD)]
user32.IsWindow.argtypes = [wt.HWND]
kernel32.CreateProcessW.argtypes = [wt.LPCWSTR, wt.LPWSTR, ctypes.c_void_p, ctypes.c_void_p, wt.BOOL, wt.DWORD,
                                    ctypes.c_void_p, wt.LPCWSTR, ctypes.POINTER(STARTUPINFOW),
                                    ctypes.POINTER(PROCESS_INFORMATION)]
kernel32.CreateJobObjectW.restype = wt.HANDLE
kernel32.CreateJobObjectW.argtypes = [ctypes.c_void_p, wt.LPCWSTR]
kernel32.SetInformationJobObject.argtypes = [wt.HANDLE, ctypes.c_int, ctypes.c_void_p, wt.DWORD]
kernel32.AssignProcessToJobObject.argtypes = [wt.HANDLE, wt.HANDLE]
kernel32.TerminateJobObject.argtypes = [wt.HANDLE, wt.UINT]
kernel32.ResumeThread.argtypes = [wt.HANDLE]
kernel32.WaitForSingleObject.argtypes = [wt.HANDLE, wt.DWORD]
kernel32.GetExitCodeProcess.argtypes = [wt.HANDLE, ctypes.POINTER(wt.DWORD)]
kernel32.CloseHandle.argtypes = [wt.HANDLE]
kernel32.CreatePipe.argtypes = [ctypes.POINTER(wt.HANDLE), ctypes.POINTER(wt.HANDLE), ctypes.c_void_p, wt.DWORD]
kernel32.SetHandleInformation.argtypes = [wt.HANDLE, wt.DWORD, wt.DWORD]
kernel32.ReadFile.argtypes = [wt.HANDLE, ctypes.c_void_p, wt.DWORD, ctypes.POINTER(wt.DWORD), ctypes.c_void_p]
kernel32.CreateFileW.restype = wt.HANDLE
kernel32.CreateFileW.argtypes = [wt.LPCWSTR, wt.DWORD, wt.DWORD, ctypes.c_void_p, wt.DWORD, wt.DWORD, wt.HANDLE]


# Desktops

def object_name(handle):
    """A desktop's name, or None."""
    if not handle:
        return None
    buffer = ctypes.create_unicode_buffer(256)
    needed = wt.DWORD(0)
    if not user32.GetUserObjectInformationW(handle, UOI_NAME, buffer, ctypes.sizeof(buffer), ctypes.byref(needed)):
        return None
    return buffer.value


def own_desktop():
    """The calling thread's desktop's name."""
    return object_name(user32.GetThreadDesktop(kernel32.GetCurrentThreadId()))


def input_desktop():
    """The input desktop's name (the one on the monitors), or None when it can't be opened (a locked PC's)."""
    handle = user32.OpenInputDesktop(0, False, 0x0001)  # DESKTOP_READOBJECTS
    try:
        return object_name(handle)
    finally:
        if handle:
            user32.CloseDesktop(handle)


def off_input_desktop():
    """Whether this thread is on a desktop of its own: not the user's `Default`, and not the one on the monitors (r-interface
    play's own check, native/src/play/desktop.rs)."""
    mine, shown = own_desktop(), input_desktop()
    return mine is not None and mine.lower() != 'default' and (shown is None or mine.lower() != shown.lower())


# run

def _job_killed_on_close():
    job = kernel32.CreateJobObjectW(None, None)
    if not job:
        raise OSError(ctypes.get_last_error(), 'CreateJobObject')
    info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION()
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    if not kernel32.SetInformationJobObject(job, JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS, ctypes.byref(info), ctypes.sizeof(info)):
        raise OSError(ctypes.get_last_error(), 'SetInformationJobObject')
    return job


def _quote(argument):
    """One argument as CommandLineToArgvW reads it back."""
    if argument and not any(c in argument for c in ' \t"'):
        return argument
    out, slashes = '"', 0
    for c in argument:
        if c == '\\':
            slashes += 1
            continue
        out += '\\' * (slashes * 2 + 1) + '"' if c == '"' else '\\' * slashes + c
        slashes = 0
    return out + '\\' * (slashes * 2) + '"'


def _relay(read_handle, sink):
    buffer = ctypes.create_string_buffer(65536)
    got = wt.DWORD(0)
    while kernel32.ReadFile(read_handle, buffer, len(buffer), ctypes.byref(got), None) and got.value:
        sink.write(buffer.raw[:got.value].decode('utf-8', 'replace'))
        sink.flush()
    kernel32.CloseHandle(read_handle)


def run(command, desktop=None, cwd=None, env=(), timeout=None):
    """Runs `command` on a desktop of its own (made here), its output relayed; returns its exit code."""
    desktop = desktop or f'r-interface-hidden-{os.getpid()}'
    for item in env:
        name, _, value = item.partition('=')
        os.environ[name] = value
    handle = user32.CreateDesktopW(desktop, None, None, 0, DESKTOP_ALL, None)
    if not handle:
        raise OSError(ctypes.get_last_error(), f'CreateDesktop {desktop}')
    read, write = wt.HANDLE(), wt.HANDLE()
    if not kernel32.CreatePipe(ctypes.byref(read), ctypes.byref(write), None, 0):
        raise OSError(ctypes.get_last_error(), 'CreatePipe')
    kernel32.SetHandleInformation(write, 1, 1)  # HANDLE_FLAG_INHERIT
    nothing = kernel32.CreateFileW('NUL', 0x80000000, 3, None, 3, 0, None)
    kernel32.SetHandleInformation(nothing, 1, 1)
    startup = STARTUPINFOW()
    startup.cb = ctypes.sizeof(startup)
    startup.lpDesktop = f'WinSta0\\{desktop}'
    startup.dwFlags = STARTF_USESHOWWINDOW | STARTF_USESTDHANDLES
    startup.wShowWindow = SW_SHOWNOACTIVATE
    startup.hStdInput, startup.hStdOutput, startup.hStdError = nothing, write, write
    info = PROCESS_INFORMATION()
    line = ctypes.create_unicode_buffer(' '.join(_quote(part) for part in command))
    job = _job_killed_on_close()
    flags = CREATE_SUSPENDED | CREATE_NO_WINDOW
    created = kernel32.CreateProcessW(None, line, None, None, True, flags | CREATE_BREAKAWAY_FROM_JOB, None, cwd,
                                      ctypes.byref(startup), ctypes.byref(info))
    if not created:
        # (a job this launcher runs in may not let its children break away: the command then stays in both)
        created = kernel32.CreateProcessW(None, line, None, None, True, flags, None, cwd, ctypes.byref(startup),
                                          ctypes.byref(info))
    error = ctypes.get_last_error()
    kernel32.CloseHandle(write)
    kernel32.CloseHandle(nothing)
    if not created:
        user32.CloseDesktop(handle)
        raise OSError(error, f'CreateProcess {command[0]}')
    if not kernel32.AssignProcessToJobObject(job, info.hProcess):
        print(f'hidden_desktop: the command is in no job of its own ({ctypes.get_last_error()}): stop it by its pid',
              file=sys.stderr)
    kernel32.ResumeThread(info.hThread)
    kernel32.CloseHandle(info.hThread)
    print(f'hidden_desktop: desktop {desktop}, pid {info.dwProcessId}: {" ".join(command)}', flush=True)
    pump = threading.Thread(target=_relay, args=(read, sys.stdout), daemon=True)
    pump.start()
    started = time.time()
    while kernel32.WaitForSingleObject(info.hProcess, 1000) == WAIT_TIMEOUT:
        if timeout and time.time() - started > timeout:
            print(f'hidden_desktop: timed out after {timeout} s: stopping the command and all it started', flush=True)
            kernel32.TerminateJobObject(job, 124)
    code = wt.DWORD(0)
    kernel32.GetExitCodeProcess(info.hProcess, ctypes.byref(code))
    pump.join(5)
    # (whatever the command left running on the desktop goes with the job)
    kernel32.TerminateJobObject(job, 1)
    kernel32.CloseHandle(job)
    kernel32.CloseHandle(info.hProcess)
    user32.CloseDesktop(handle)
    return code.value


# The driver

WM_CLOSE = 0x0010
WM_KEYDOWN, WM_KEYUP, WM_CHAR = 0x0100, 0x0101, 0x0102
WM_MOUSEMOVE, WM_MOUSEWHEEL = 0x0200, 0x020A
# a button's press, its release, and its MK_ flag
BUTTONS = {1: (0x0201, 0x0202, 0x0001), 2: (0x0204, 0x0205, 0x0002), 3: (0x0207, 0x0208, 0x0010)}
# (virtual key, scan code[, extended]) as a US keyboard sends them
KEYS = {'W': (0x57, 0x11), 'A': (0x41, 0x1E), 'S': (0x53, 0x1F), 'D': (0x44, 0x20), 'E': (0x45, 0x12),
        'Q': (0x51, 0x10), 'R': (0x52, 0x13), 'F': (0x46, 0x21), 'G': (0x47, 0x22), 'C': (0x43, 0x2E),
        'X': (0x58, 0x2D), 'Z': (0x5A, 0x2C), 'Space': (0x20, 0x39), 'Escape': (0x1B, 0x01),
        'Enter': (0x0D, 0x1C), 'Tab': (0x09, 0x0F), 'Backspace': (0x08, 0x0E),
        'LeftShift': (0xA0, 0x2A), 'LeftControl': (0xA2, 0x1D), 'F7': (0x76, 0x41), 'F8': (0x77, 0x42),
        'F9': (0x78, 0x43), 'Up': (0x26, 0x48, 1), 'Down': (0x28, 0x50, 1), 'Left': (0x25, 0x4B, 1),
        'Right': (0x27, 0x4D, 1)}
for _digit in range(1, 10):
    KEYS[str(_digit)] = (0x30 + _digit, 0x01 + _digit)
KEYS['0'] = (0x30, 0x0B)


def refuse_on_input_desktop():
    if not off_input_desktop():
        print(f'hidden_desktop: REFUSED: this process is on the desktop on the monitors ({own_desktop()}); start it '
              'with `hidden_desktop.py run`')
        sys.exit(9)


def windows(title='r-interface play'):
    """This desktop's visible top-level windows with that title: (hwnd, pid)."""
    found = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def each(hwnd, _):
        if user32.IsWindowVisible(hwnd):
            buffer = ctypes.create_unicode_buffer(256)
            user32.GetWindowTextW(hwnd, buffer, 256)
            if buffer.value == title:
                pid = wt.DWORD(0)
                user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
                found.append((hwnd, pid.value))
        return True

    user32.EnumWindows(each, 0)
    return found


def letterbox(available, viewport):
    """r-interface's `letterbox` (native/src/play/window.rs): the frame's rect (x, y, w, h) in `available` (w, h)."""
    (aw, ah), (vw, vh) = available, viewport
    if aw / ah > vw / vh:
        w, h = ah * vw / vh, ah
    else:
        w, h = aw, aw * vh / vw
    return (aw - w) / 2, (ah - h) / 2, w, h


class Window:
    """An r-interface play window on this desktop, its input posted (module docs)."""

    def __init__(self, hwnd, pid, viewport=(1600, 900), script=None):
        self.hwnd, self.pid, self.viewport = hwnd, pid, viewport
        self.script = script if script is not None else os.environ.get('R_INTERFACE_PLAY_INPUT_SCRIPT')
        self.buttons = 0

    @classmethod
    def wait(cls, viewport=(1600, 900), timeout=120, title='r-interface play'):
        refuse_on_input_desktop()
        deadline = time.time() + timeout
        while time.time() < deadline:
            found = windows(title)
            if found:
                return cls(*found[0], viewport)
            time.sleep(0.5)
        raise TimeoutError(f'no visible "{title}" window on desktop {own_desktop()} in {timeout} s')

    def alive(self):
        return bool(user32.IsWindow(self.hwnd))

    def client(self):
        """The client area's size in pixels, and the window's scale (its DPI / 96)."""
        rect = wt.RECT()
        user32.GetClientRect(self.hwnd, ctypes.byref(rect))
        return rect.right, rect.bottom, user32.GetDpiForWindow(self.hwnd) / 96.0

    def pixel(self, x, y):
        """A GUI pixel of the viewport as the window's client pixel, where r-interface shows the frame."""
        width, height, scale = self.client()
        left, top, w, h = letterbox((width / scale, height / scale), self.viewport)
        return round((left + x / self.viewport[0] * w) * scale), round((top + y / self.viewport[1] * h) * scale)

    def post(self, message, wparam, lparam):
        if not user32.PostMessageW(self.hwnd, message, wparam, lparam):
            raise OSError(ctypes.get_last_error(), f'PostMessage {message:#x}')

    def key_event(self, name, down):
        vk, scan, *extended = KEYS[name]
        lparam = 1 | (scan << 16) | ((1 if extended else 0) << 24)
        if not down:
            lparam |= (1 << 30) | (1 << 31)
        self.post(WM_KEYDOWN if down else WM_KEYUP, vk, lparam)

    def key(self, name, hold=0.08):
        self.key_event(name, True)
        time.sleep(hold)
        self.key_event(name, False)

    def text(self, text):
        for char in text:
            self.post(WM_CHAR, ord(char), 1)

    def _lparam(self, x, y):
        px, py = self.pixel(x, y)
        return ((py & 0xFFFF) << 16) | (px & 0xFFFF)

    def move(self, x, y):
        """The cursor to GUI pixel (x, y): posted one pixel off first, so winit, which found the cursor gone (module
        docs), sees it enter and then move to (x, y), and egui has its position for a button that follows."""
        px, py = self.pixel(x, y)
        self.post(WM_MOUSEMOVE, self.buttons, ((py & 0xFFFF) << 16) | ((px + (1 if px == 0 else -1)) & 0xFFFF))
        self.post(WM_MOUSEMOVE, self.buttons, ((py & 0xFFFF) << 16) | (px & 0xFFFF))

    def button(self, x, y, down, button=1):
        """A press or a release at GUI pixel (x, y), after a move there."""
        pressed, released, flag = BUTTONS[button]
        self.move(x, y)
        self.buttons = (self.buttons | flag) if down else (self.buttons & ~flag)
        self.post(pressed if down else released, self.buttons, self._lparam(x, y))

    def click(self, x, y, button=1, hold=0.0):
        """A press and release at GUI pixel (x, y); with no hold both go together, so winit takes them in one frame."""
        if hold:
            self.button(x, y, True, button)
            time.sleep(hold)
            self.button(x, y, False, button)
            return
        pressed, released, flag = BUTTONS[button]
        self.move(x, y)
        self.post(pressed, self.buttons | flag, self._lparam(x, y))
        self.post(released, self.buttons, self._lparam(x, y))

    def wheel(self, notches, x, y):
        self.move(x, y)
        self.post(WM_MOUSEWHEEL, (int(notches * 120) & 0xFFFF) << 16, self._lparam(x, y))

    def motion(self, dx, dy):
        """A locked mouse's raw motion (winit's DeviceEvent::MouseMotion), through r-interface play's R_INTERFACE_PLAY_INPUT_SCRIPT."""
        if not self.script:
            raise RuntimeError('raw motion needs R_INTERFACE_PLAY_INPUT_SCRIPT=<file> set for r-interface play')
        with open(self.script, 'a', encoding='utf-8') as out:
            out.write(json.dumps({'motion': [dx, dy]}) + '\n')

    def close(self):
        self.post(WM_CLOSE, 0, 0)


def main():
    command = sys.argv[1] if len(sys.argv) > 1 else None
    if command == 'where':
        print(f'desktop {own_desktop()}, input desktop {input_desktop()}, a desktop of its own: {off_input_desktop()}')
        return
    if command == 'find':
        refuse_on_input_desktop()
        found = windows()
        if not found:
            print('no r-interface play window on this desktop')
            sys.exit(4)
        window = Window(*found[0])
        print(window.hwnd, window.pid, *window.client())
        return
    if command != 'run' or '--' not in sys.argv:
        print(__doc__)
        sys.exit(2)
    split = sys.argv.index('--')
    options, target = sys.argv[2:split], sys.argv[split + 1:]
    settings = {'--desktop': None, '--cwd': None, '--timeout': None}
    env = []
    for name, value in zip(options[::2], options[1::2]):
        if name == '--env':
            env.append(value)
        elif name in settings:
            settings[name] = value
        else:
            print(f'run: unknown option {name}')
            sys.exit(2)
    timeout = float(settings['--timeout']) if settings['--timeout'] else None
    sys.exit(run(target, settings['--desktop'], settings['--cwd'], env, timeout))


if __name__ == '__main__':
    main()
