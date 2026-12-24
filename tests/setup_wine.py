"""Test of the Windows installer under Wine (run by tools/build-windows.sh --test, in its Wine image):
    python3 tests/setup_wine.py dubplate-setup.exe dubplate.exe 1.0.0-rc.3

Installs silently (/S), as a Windows user would without an administrator, and checks: the program
in %LOCALAPPDATA%\\Programs\\dubplate, the Start-menu entry, the entry in Settings -> Apps. Then the
updater's swap on the installed copy ("Go back" to a planted older version: the same code an
update runs), which must also change the version Settings -> Apps shows, and a start of the page,
which puts it back, and the installer run again while dubplate is open (it must refuse). Then uninstalls: everything goes but dubplate's own data.
"""
import glob
import os
import subprocess
import sys
import tempfile
import time

setup, built, version = os.path.abspath(sys.argv[1]), os.path.abspath(sys.argv[2]), sys.argv[3]
KEY = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\dubplate"
users = os.path.join(os.environ.get("WINEPREFIX", os.path.expanduser("~/.wine")), "drive_c", "users")


def wine(*args, timeout=120):
    # output through a file, not a pipe: with another Wine program running, a pipe can be held
    # open by Wine's own helpers after the program has ended
    with tempfile.TemporaryFile() as out:
        code = subprocess.run(["wine", *args], stdout=out, stderr=subprocess.STDOUT, timeout=timeout,
                              stdin=subprocess.DEVNULL).returncode
        out.seek(0)
        return code, out.read().decode(errors="replace").replace("\r", "")


def settle():
    subprocess.run(["wineserver", "-w"], timeout=120)


def one(pattern):
    found = glob.glob(os.path.join(users, *pattern.split("/")))
    assert len(found) == 1, f"{pattern}: {found}"
    return found[0]


def shown(name):
    code, out = wine("reg", "query", KEY, "/v", name)
    return out.split()[-1] if code == 0 and out.split() else None


def same(a, b):
    with open(a, "rb") as x, open(b, "rb") as y:
        return x.read() == y.read()


def windows(path):
    """run it the way Windows would: by its C:\\ path, not Wine's Z:\\ view of the same file"""
    return subprocess.run(["winepath", "-w", path], capture_output=True, text=True, check=True).stdout.strip()


code, _ = wine(setup, "/S")
settle()
assert code == 0, f"the installer failed ({code})"
exe = one("*/AppData/Local/Programs/dubplate/dubplate.exe")
inst = os.path.dirname(exe)
assert same(exe, built), "the installed program isn't the one built"
assert os.path.isfile(os.path.join(inst, "uninstall.exe")), "no uninstaller"
one("*/AppData/Roaming/Microsoft/Windows/Start Menu/Programs/dubplate.lnk")
assert shown("DisplayName") == "dubplate" and shown("DisplayVersion") == version, "Settings -> Apps entry"
code, out = wine("reg", "query", KEY, "/v", "UninstallString")
assert "uninstall.exe" in out, out
code, out = wine(windows(exe), "--version")
assert code == 0 and out.strip() == f"dubplate {version}", out
print(f"installed {version} in {inst}, with a Start-menu entry and Settings -> Apps entry")

# the updater's swap, where the installer put it: "Go back" to a planted "0.9.0"
appdir = os.path.join(os.path.dirname(os.path.dirname(inst)), "dubplate")
os.makedirs(os.path.join(appdir, "previous"), exist_ok=True)
older = os.path.join(appdir, "previous", "dubplate-0.9.0.exe")
with open(built, "rb") as f:
    planted = f.read() + b"\0" * 64  # the same program with other bytes, to see it land
with open(older, "wb") as g:
    g.write(planted)
code, out = wine(windows(exe), "update", "--rollback")
settle()
assert code == 0 and "Went back to dubplate 0.9.0" in out, out
with open(exe, "rb") as f:
    assert f.read() == planted, "the installed program wasn't replaced"
assert same(os.path.join(appdir, "previous", f"dubplate-{version}.exe"), built), "no backup of the version replaced"
assert shown("DisplayVersion") == "0.9.0", f"Settings -> Apps still says {shown('DisplayVersion')}"
left = [f for f in os.listdir(inst) if f not in ("dubplate.exe", "uninstall.exe")]
print(f"\"Go back\" swapped the installed copy; Settings -> Apps followed; left beside it: {left or 'nothing'}")

# starting the page puts back the version the program is (the planted copy is really this version)
log = tempfile.TemporaryFile()
page = subprocess.Popen(["wine", windows(exe), "serve", "--no-browser", "--port", "18799"],
                        stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
try:
    for _ in range(60):
        if shown("DisplayVersion") == version:
            break
        time.sleep(1)
    if shown("DisplayVersion") != version:
        log.seek(0)
        sys.exit(f"starting the page didn't correct Settings -> Apps:\n{log.read().decode(errors='replace')}")
    # the installer again, with dubplate open: it must stop and change nothing
    code, out = wine(setup, "/S")
    assert code == 2, f"the installer ran over an open dubplate ({code}): {out}"
    with open(exe, "rb") as f:
        assert f.read() == planted, "the installer changed an open dubplate"
finally:
    page.kill()
    subprocess.run(["wineserver", "-k"])
    settle()
print("starting the page put Settings -> Apps back in step; the installer refused while dubplate was open")

code, _ = wine(windows(os.path.join(inst, "uninstall.exe")), "/S")
for _ in range(60):  # the uninstaller runs on from a copy of itself
    if not os.path.exists(inst):
        break
    time.sleep(1)
settle()
assert not os.path.exists(inst), f"left after uninstalling: {os.listdir(inst)}"
assert not glob.glob(os.path.join(users, "*/AppData/Roaming/Microsoft/Windows/Start Menu/Programs/dubplate.lnk"))
assert shown("DisplayName") is None, "the Settings -> Apps entry is still there"
assert os.path.isdir(os.path.join(appdir, "previous")), "the uninstaller removed dubplate's own data"
print("uninstalled: program, Start-menu entry and Settings -> Apps entry gone, dubplate's data kept")
