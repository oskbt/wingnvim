# -*- coding: utf-8 -*-
"""放置したあとの操作で止まらないかを調べる E2E テスト (インストール済みの wingnvim を実際に動かす)。

  python tests\\e2e_idle.py            5・10・20・40 分の放置を順に試す (合計 75 分強)
  python tests\\e2e_idle.py 0.3 1      放置する分数を指定 (試走用)

1 回の放置ごとに:
  1. 待機ウィンドウをタブ 2 つで呼び出し (W。--new-window なので既存のウィンドウには触らない)、次の待機ウィンドウができるのを待つ
  2. 何も触らずに放置する
  3. 待機ウィンドウをファイル付きで呼び出し、表示されるまで・ファイル名がタイトルに出るまでの時間を測る
  4. W のタブをマウスでクリックして切り替え、タイトルが変わるまでの時間を測る (行きと帰り)
  5. 2 つのウィンドウを閉じ、消えるまでの時間を測る
マウスとキーボードは本物の入力を送る (SendInput)。操作の瞬間は PC を触らないこと。
各時間が STALL_MS を超えたら「止まった」と数える。wingnvim のログ (%TEMP%\\wingnvim.log) に出た
「nvim unresponsive」も拾う。結果は %TEMP%\\wingnvim-e2e\\results.txt に追記する。
"""
import ctypes
import ctypes.wintypes as wt
import os
import subprocess
import sys
import time

EXE = r"C:\Program Files\wingnvim\wingnvim.exe"
WORK = os.path.join(os.environ["TEMP"], "wingnvim-e2e")
LOG = os.path.join(os.environ["TEMP"], "wingnvim.log")
RESULTS = os.path.join(WORK, "results.txt")
STALL_MS = 2000
TIMEOUT_S = 90

u32 = ctypes.windll.user32
u32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
u32.GetPropW.restype = ctypes.c_void_p
u32.GetPropW.argtypes = [wt.HWND, wt.LPCWSTR]
u32.FindWindowExW.restype = wt.HWND
u32.FindWindowExW.argtypes = [wt.HWND, wt.HWND, wt.LPCWSTR, wt.LPCWSTR]
u32.IsWindowVisible.argtypes = [wt.HWND]
u32.IsWindow.argtypes = [wt.HWND]
u32.GetWindowTextW.argtypes = [wt.HWND, wt.LPWSTR, ctypes.c_int]
u32.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
u32.SetForegroundWindow.argtypes = [wt.HWND]
u32.ClientToScreen.argtypes = [wt.HWND, ctypes.POINTER(wt.POINT)]
u32.GetClientRect.argtypes = [wt.HWND, ctypes.POINTER(wt.RECT)]
u32.GetDpiForWindow.argtypes = [wt.HWND]
u32.ShowWindow.argtypes = [wt.HWND, ctypes.c_int]
WM_CLOSE = 0x0010


def out(msg):
    line = time.strftime("%H:%M:%S ") + msg
    print(line, flush=True)
    with open(RESULTS, "a", encoding="utf-8") as f:
        f.write(line + "\n")


def windows():
    """wingnvim のウィンドウをすべて返す"""
    res, h = [], None
    while True:
        h = u32.FindWindowExW(None, h, "wingnvim", None)
        if not h:
            return res
        res.append(h)


def is_standby(h):
    return bool(u32.GetPropW(h, "nvimgui_standby"))


def title(h):
    buf = ctypes.create_unicode_buffer(1024)
    u32.GetWindowTextW(h, buf, 1024)
    return buf.value


def find_standby():
    for h in windows():
        if is_standby(h):
            return h
    return None


def wait(cond, timeout=TIMEOUT_S, step=0.005):
    """cond() が真になるまで待ち、かかった ms を返す (時間切れは None)"""
    t0 = time.perf_counter()
    while time.perf_counter() - t0 < timeout:
        if cond():
            return (time.perf_counter() - t0) * 1000
        time.sleep(step)
    return None


def wait_standby(settle):
    """待機ウィンドウができるまで待ち、準備 (空打ち・メモリの固定) が済むよう少し置く"""
    if wait(lambda: find_standby() is not None, 120, 0.2) is None:
        raise RuntimeError("待機ウィンドウができない (トレイの常駐は動いているか)")
    time.sleep(settle)
    return find_standby()


def launch(*files):
    # --new-window: 開いている既存のウィンドウには渡さない (テストが触るのは、自分で呼び出した待機ウィンドウだけ)
    subprocess.Popen([EXE, "--new-window", *files], cwd=WORK)


def foreground(h):
    # ほかのプロセスから前面にするには、直前に入力があったことにする (Alt を押して離す)
    u32.keybd_event(0x12, 0, 0, 0)
    u32.keybd_event(0x12, 0, 2, 0)
    u32.ShowWindow(h, 9)
    u32.SetForegroundWindow(h)
    time.sleep(0.3)


def click_tab(h, index):
    """タブバーの index 番目 (0 始まり) のタブの左寄りをクリックする (右端は閉じるボタン)"""
    rc = wt.RECT()
    u32.GetClientRect(h, ctypes.byref(rc))
    n = 2
    avail = max(rc.right - 4 - 4 - 32, 100)
    tw = min((avail - 2 * (n - 1)) // n, 200)
    pt = wt.POINT(int(4 + index * (tw + 2) + tw * 0.3), 12)
    u32.ClientToScreen(h, ctypes.byref(pt))
    u32.SetCursorPos(pt.x, pt.y)
    time.sleep(0.05)
    u32.mouse_event(2, 0, 0, 0, 0)
    u32.mouse_event(4, 0, 0, 0, 0)


def log_size():
    try:
        return os.path.getsize(LOG)
    except OSError:
        return 0


def log_since(pos):
    try:
        with open(LOG, "rb") as f:
            f.seek(pos)
            return f.read().decode("utf-8", "replace")
    except OSError:
        return ""


def fmt(ms):
    if ms is None:
        return "時間切れ (%d 秒)" % TIMEOUT_S
    return "%.0f ms%s" % (ms, "  ← 止まった" if ms > STALL_MS else "")


def close_and_time(h):
    u32.PostMessageW(h, WM_CLOSE, 0, 0)
    return wait(lambda: not u32.IsWindow(h))


def trial(minutes, settle):
    tag = ("%g" % minutes).replace(".", "_")
    names = {k: "e2e_%s_%s.txt" % (tag, k) for k in ("a", "b", "call")}
    for n in names.values():
        with open(os.path.join(WORK, n), "w", encoding="utf-8") as f:
            f.write("wingnvim e2e %s\n" % n)
    out("=== 放置 %g 分 ===" % minutes)
    # 1. タブ 2 つのウィンドウ W (待機ウィンドウを 1 つ使う)
    w = wait_standby(settle)
    launch(names["a"], names["b"])
    if wait(lambda: u32.IsWindowVisible(w) and title(w).startswith(names["a"])) is None:
        out("準備に失敗: タブ 2 つのウィンドウが出ない")
        return False
    sb = wait_standby(settle)
    # 2. 放置
    out("放置を始める (%g 分)。この間は触らない" % minutes)
    time.sleep(minutes * 60)
    sb = find_standby() or wait_standby(settle)
    if sb == w or not u32.IsWindow(w):
        out("準備に失敗: 待機ウィンドウか W がない")
        return False
    pos = log_size()
    results = []
    # 3. 待機ウィンドウを呼び出す
    launch(names["call"])
    t0 = time.perf_counter()
    shown = wait(lambda: u32.IsWindowVisible(sb))
    opened = wait(lambda: title(sb).startswith(names["call"]))
    opened = None if opened is None or shown is None else (time.perf_counter() - t0) * 1000
    results += [("待機ウィンドウが表示される", shown), ("呼び出したファイルが開く", opened)]
    time.sleep(1.0)
    # 4. W のタブを切り替える (いまは 1 つ目のタブ)
    foreground(w)
    click_tab(w, 1)
    results.append(("タブ 2 へ切り替え", wait(lambda: title(w).startswith(names["b"]))))
    time.sleep(0.5)
    click_tab(w, 0)
    results.append(("タブ 1 へ切り替え", wait(lambda: title(w).startswith(names["a"]))))
    time.sleep(0.5)
    # 5. 閉じる
    results.append(("W を閉じる", close_and_time(w)))
    results.append(("呼び出したウィンドウを閉じる", close_and_time(sb)))
    time.sleep(1.0)
    text = log_since(pos)
    health = [l.strip() for l in text.splitlines() if "health: nvim" in l]
    notes = [l.strip() for l in text.splitlines() if "prewarm took" in l or "files opened" in l]
    ok = True
    for name, ms in results:
        out("  %-28s %s" % (name, fmt(ms)))
        if ms is None or ms > STALL_MS:
            ok = False
    for l in health:
        out("  ログ: " + l)
        ok = False
    for l in notes:
        out("  ログ: " + l)
    out("  結果: " + ("止まらなかった" if ok else "止まった"))
    return ok


def main():
    os.makedirs(WORK, exist_ok=True)
    mins = [float(a) for a in sys.argv[1:]] or [5, 10, 20, 40]
    settle = 5 if max(mins) < 2 else 30
    out("E2E 開始: 放置 %s 分, exe %s" % (mins, EXE))
    res = []
    for m in mins:
        try:
            res.append((m, trial(m, settle)))
        except Exception as e:  # 1 回の失敗で残りを止めない
            out("  失敗: %r" % (e,))
            res.append((m, False))
    out("まとめ: " + ", ".join("%g 分=%s" % (m, "OK" if ok else "NG") for m, ok in res))


if __name__ == "__main__":
    main()
